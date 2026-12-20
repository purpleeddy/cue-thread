//! Local session archives and recoverable recording drafts.

use crate::storage::{FILE_MANAGER, private_dir, private_file_options};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    Event,
    captions::{ArchivedCaption, CaptionStatus, HISTORY_PAGE, HISTORY_STEP, HistoryAction},
    live::InputSource,
    platform,
    speakers::Profile,
};

const SCHEMA: u32 = 2;
const META: &str = "session.json";
const CAPTIONS: &str = "captions.jsonl";
const AUDIO: &str = "audio";
const RECORDING: &str = "recording.opus";
const TIMELINE: &str = "timeline.json";
const MAX_META_BYTES: u64 = 16_384;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct SessionMeta {
    #[serde(default)]
    pub target: crate::recognition::Language,
    schema_version: u32,
    pub id: String,
    pub title: String,
    pub created_at_ms: u64,
    pub elapsed_ms: u64,
    pub caption_count: usize,
    #[serde(default)]
    pub audio_bytes: u64,
    /// Inputs that produced captions, in `InputSource::ALL` order. Records saved
    /// before this field existed get it from their captions when listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<InputSource>,
    /// The speakers heard most, at most `FACES`, for the library row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speakers: Vec<Profile>,
    #[serde(default)]
    pub speaker_count: usize,
}

const FACES: usize = 3;

/// Which inputs were heard and who spoke most, from the captions in their order.
fn summarize<'a>(
    captions: impl Iterator<Item = (InputSource, Option<&'a Profile>)>,
) -> (Vec<InputSource>, Vec<Profile>, usize) {
    let mut heard = [false; 2];
    // Each speaker keeps its first position, its caption count and its latest profile.
    let mut speakers = Vec::<(usize, Profile)>::new();
    for (source, speaker) in captions {
        heard[source.index()] = true;
        let Some(speaker) = speaker else { continue };
        match speakers
            .iter_mut()
            .find(|(_, known)| known.id == speaker.id)
        {
            Some((count, known)) => {
                *count += 1;
                *known = speaker.clone();
            }
            None => speakers.push((1, speaker.clone())),
        }
    }
    let sources = InputSource::ALL
        .into_iter()
        .filter(|source| heard[source.index()])
        .collect();
    let count = speakers.len();
    // A stable sort keeps first appearance as the tie break.
    speakers.sort_by(|(a, _), (b, _)| b.cmp(a));
    let faces = speakers
        .into_iter()
        .take(FACES)
        .map(|(_, profile)| profile)
        .collect();
    (sources, faces, count)
}

fn summarize_file(path: &Path) -> io::Result<(Vec<InputSource>, Vec<Profile>, usize)> {
    #[derive(Deserialize)]
    struct Line {
        source: InputSource,
        speaker: Option<Profile>,
    }
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let lines = BufReader::new(File::open(path)?)
        .lines()
        .map(|line| Ok(serde_json::from_str::<Line>(&line?)?))
        .collect::<io::Result<Vec<Line>>>()?;
    Ok(summarize(
        lines
            .iter()
            .map(|line| (line.source, line.speaker.as_ref())),
    ))
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Draft {
    pub id: String,
    pub created_at_ms: u64,
}

impl Draft {
    pub fn start() -> Self {
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            id: format!("{:x}-{:x}", clock.as_nanos(), std::process::id()),
            created_at_ms: clock.as_millis() as u64,
        }
    }
}

pub(crate) struct Save {
    pub target: crate::recognition::Language,
    pub id: String,
    pub title: String,
    pub created_at_ms: u64,
    pub elapsed_ms: u64,
    pub captions: Vec<ArchivedCaption>,
    pub include_audio: bool,
}

pub(crate) struct Opened {
    pub meta: SessionMeta,
    captions: Vec<ArchivedCaption>,
    page_end: usize,
}

impl Opened {
    #[cfg(any(test, target_os = "macos"))]
    pub fn captions(&self) -> &[ArchivedCaption] {
        &self.captions
    }

    #[cfg(any(test, target_os = "macos"))]
    pub fn seek(&mut self, ms: u64) {
        let index = self
            .captions
            .partition_point(|row| row.at_ms.max(0) as u64 <= ms)
            .saturating_sub(1);
        if !(self.page_end.saturating_sub(HISTORY_PAGE)..self.page_end).contains(&index) {
            self.page_end = (index + HISTORY_STEP)
                .max(HISTORY_PAGE)
                .min(self.captions.len());
        }
    }

    pub fn navigate(&mut self, action: HistoryAction) {
        self.page_end = match action {
            HistoryAction::Older => self
                .page_end
                .saturating_sub(HISTORY_STEP)
                .max(self.captions.len().min(HISTORY_PAGE)),
            HistoryAction::Newer => (self.page_end + HISTORY_STEP).min(self.captions.len()),
            HistoryAction::Latest => self.captions.len(),
            HistoryAction::Pause => self.page_end,
        };
    }

    pub fn page(&self) -> (&[ArchivedCaption], serde_json::Value) {
        let start = self.page_end.saturating_sub(HISTORY_PAGE);
        (
            &self.captions[start..self.page_end],
            serde_json::json!({
                "older_count": start,
                "newer_count": self.captions.len() - self.page_end,
                "following": self.page_end == self.captions.len(),
            }),
        )
    }
}

pub(crate) enum Command {
    Save(Save),
    Open(String),
    Reveal(String),
    Trash(String),
    #[cfg(target_os = "macos")]
    TrashAudio(String),
}

pub(crate) enum Change {
    Listed(Result<Vec<SessionMeta>, String>),
    Saved(Result<SessionMeta, String>),
    Opened(Result<Opened, String>),
    Revealed(Result<(), String>),
    Trashed(Result<String, String>),
    #[cfg(target_os = "macos")]
    AudioTrashed(Result<SessionMeta, String>),
}

pub(crate) fn start(events: Sender<Event>) -> (Sender<Command>, thread::JoinHandle<()>) {
    let (commands, inbox) = mpsc::channel();
    let worker = thread::spawn(move || {
        let root = archive_root();
        let mut records = Vec::<(SessionMeta, PathBuf)>::new();
        let listed = match &root {
            Ok(root) => read_index(root).map(|index| {
                records = index;
                records.iter().map(|(meta, _)| meta.clone()).collect()
            }),
            Err(error) => Err(error.clone()),
        };
        let _ = events.send(Event::Library(Change::Listed(listed)));

        for command in inbox {
            let locate = |id: &str| records.iter().find(|(meta, _)| meta.id == id);
            let change = match command {
                Command::Save(save) => {
                    let result = match (locate(&save.id), &root) {
                        (Some((meta, _)), _) => Ok(meta.clone()),
                        (None, Ok(root)) => save_record(root, save).map(|(meta, path)| {
                            records.push((meta.clone(), path));
                            meta
                        }).map_err(|_| "번역 기록을 저장하지 못했습니다. 저장 공간과 폴더 권한을 확인한 뒤 다시 시도하세요.".into()),
                        (None, Err(error)) => Err(error.clone()),
                    };
                    Change::Saved(result)
                }
                Command::Open(id) => Change::Opened(
                    locate(&id)
                        .ok_or_else(|| "선택한 번역 기록을 찾을 수 없습니다.".to_string())
                        .and_then(|(meta, path)| {
                            read_record(meta.clone(), path).map_err(|_| {
                                format!("저장된 자막 파일 ‘{CAPTIONS}’을 읽지 못했습니다.")
                            })
                        }),
                ),
                Command::Reveal(id) => Change::Revealed(
                    locate(&id)
                        .filter(|(_, path)| path.symlink_metadata().is_ok_and(|info| info.is_dir()))
                        .ok_or_else(|| "선택한 기록의 폴더를 찾을 수 없습니다.".to_string())
                        .map(|(_, path)| platform::reveal_record(path)),
                ),
                #[cfg(target_os = "macos")]
                Command::TrashAudio(id) => {
                    Change::AudioTrashed(root.as_ref().map_err(Clone::clone).and_then(|root| {
                        trash_audio(root, &mut records, &id, platform::trash_record)
                    }))
                }
                Command::Trash(id) => {
                    let result = root.as_ref().map_err(Clone::clone).and_then(|root| {
                        trash_record(root, &mut records, &id, platform::trash_record)
                    });
                    Change::Trashed(result.map(|()| id))
                }
            };
            if events.send(Event::Library(change)).is_err() {
                break;
            }
        }
    });
    (commands, worker)
}

fn trash_record(
    root: &Path,
    records: &mut Vec<(SessionMeta, PathBuf)>,
    id: &str,
    move_to_trash: impl FnOnce(&Path) -> bool,
) -> Result<(), String> {
    let (index, resolved) = checked_record(root, records, id)?;
    if !move_to_trash(&resolved) {
        return Err(format!(
            "번역 기록을 휴지통으로 옮기지 못했습니다. {FILE_MANAGER}에서 기록 폴더의 접근 권한을 확인하세요."
        ));
    }
    records.remove(index);
    Ok(())
}

fn checked_record(
    root: &Path,
    records: &[(SessionMeta, PathBuf)],
    id: &str,
) -> Result<(usize, PathBuf), String> {
    let missing = || "선택한 번역 기록을 찾을 수 없습니다.".to_string();
    let index = records
        .iter()
        .position(|(meta, _)| meta.id == id)
        .ok_or_else(missing)?;
    let (_, path) = &records[index];
    let root = root.canonicalize().map_err(|_| missing())?;
    if !path.symlink_metadata().is_ok_and(|info| info.is_dir()) {
        return Err(missing());
    }
    let resolved = path.canonicalize().map_err(|_| missing())?;
    if !resolved
        .strip_prefix(&root)
        .is_ok_and(|child| child.components().count() == 3)
        || !read_meta(&resolved.join(META)).is_ok_and(|meta| meta.id == id)
    {
        return Err(missing());
    }
    Ok((index, resolved))
}

#[cfg(any(test, target_os = "macos"))]
fn trash_audio(
    root: &Path,
    records: &mut [(SessionMeta, PathBuf)],
    id: &str,
    move_to_trash: impl FnOnce(&Path) -> bool,
) -> Result<SessionMeta, String> {
    let (index, folder) = checked_record(root, records, id)?;
    let mut meta = records[index].0.clone();
    let audio = folder.join(AUDIO);
    if meta.caption_count == 0 || meta.audio_bytes == 0 || !is_directory(&audio) {
        return Err("녹음만 삭제할 수 없는 기록입니다.".into());
    }
    meta.audio_bytes = 0;
    let pending = folder.join(format!(".{}.json", Draft::start().id));
    let result = (|| {
        write_meta(&pending, &meta)?;
        if !move_to_trash(&audio) {
            return Err(io::Error::other("Failed to trash audio"));
        }
        // A successful trash cannot be undone here. read_meta also handles
        // missing audio if publishing the metadata is interrupted.
        records[index].0 = meta.clone();
        fs::rename(&pending, folder.join(META))
    })();
    if result.is_err() {
        let _ = fs::remove_file(pending);
        return Err(if records[index].0.audio_bytes == 0 {
            "녹음은 휴지통으로 옮겼지만 기록 정보를 갱신하지 못했습니다.".into()
        } else {
            format!(
                "녹음을 휴지통으로 옮기지 못했습니다. {FILE_MANAGER}에서 기록 폴더의 접근 권한을 확인하세요."
            )
        });
    }
    Ok(meta)
}

fn archive_root() -> Result<PathBuf, String> {
    let directory = std::env::var_os("CUETHREAD_LIBRARY_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::storage::data_dir().map(|p| p.join("Library")));
    directory
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "번역 기록 폴더의 위치를 확인할 수 없습니다.".into())
}

fn is_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| info.is_dir())
}

fn draft_path(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !valid_id(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut path = root.to_owned();
    for name in [".drafts", id] {
        path.push(name);
        match path.symlink_metadata() {
            Ok(info) if info.is_dir() => {}
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
pub(crate) fn draft_dir(id: &str) -> io::Result<PathBuf> {
    let path = draft_path(&archive_root().map_err(io::Error::other)?, id)?;
    private_dir().recursive(true).create(&path)?;
    Ok(path)
}

fn remove_draft(root: &Path, id: &str) -> io::Result<()> {
    match fs::remove_dir_all(draft_path(root, id)?) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn discard_draft(id: &str) -> io::Result<()> {
    remove_draft(&archive_root().map_err(io::Error::other)?, id)
}

#[cfg(target_os = "macos")]
pub(crate) fn audio_dir(id: &str) -> Option<PathBuf> {
    let root = archive_root().ok()?;
    let records = read_index(&root).ok()?;
    let (index, folder) = checked_record(&root, &records, id).ok()?;
    (records[index].0.audio_bytes > 0).then(|| folder.join(AUDIO))
}

#[cfg(target_os = "macos")]
pub(crate) fn recoverable() -> Vec<Draft> {
    let Ok(root) = archive_root() else {
        return Vec::new();
    };
    recoverable_in(&root)
}

#[cfg(target_os = "macos")]
fn recoverable_in(root: &Path) -> Vec<Draft> {
    let drafts = root.join(".drafts");
    if !is_directory(&drafts) {
        return Vec::new();
    }
    let mut found: Vec<_> = dirs(&drafts, valid_id)
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?;
            let (stamp, pid) = id.split_once('-')?;
            u32::from_str_radix(pid, 16).ok()?;
            let created_at_ms = (u128::from_str_radix(stamp, 16).ok()? / 1_000_000)
                .try_into()
                .ok()?;
            // A second app instance must not offer an active session for recovery.
            let lock = path.join(".active");
            if lock.try_exists().ok()? {
                if !lock.symlink_metadata().ok()?.is_file() {
                    return None;
                }
                let file = File::options().write(true).open(lock).ok()?;
                file.try_lock().ok()?;
            }
            let audio = path.join(AUDIO);
            if recording_size(&audio).is_err() || crate::recording::info(&audio).ok()?.1 == 0 {
                return None;
            }
            Some(Draft {
                id: id.into(),
                created_at_ms,
            })
        })
        .collect();
    if !found.is_empty() {
        // A crash can occur after publishing an archive but before draft cleanup.
        let saved = read_index(root).unwrap_or_default();
        found.retain(|draft| {
            if saved.iter().any(|(meta, _)| meta.id == draft.id) {
                let _ = remove_draft(root, &draft.id);
                return false;
            }
            true
        });
        found.sort_by_key(|draft| std::cmp::Reverse(draft.created_at_ms));
    }
    found
}

fn recording_size(audio: &Path) -> io::Result<u64> {
    if !is_directory(audio) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let opus = audio.join(RECORDING).symlink_metadata()?;
    let timeline = audio.join(TIMELINE).symlink_metadata()?;
    if !opus.is_file() || opus.len() == 0 || !timeline.is_file() || timeline.len() == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(opus.len())
}

fn dirs(parent: &Path, filter: impl Fn(&str) -> bool) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(move |entry| {
            let name = entry.file_name();
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && name.to_str().is_some_and(&filter)
            {
                Some(entry.path())
            } else {
                None
            }
        })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn read_index(root: &Path) -> Result<Vec<(SessionMeta, PathBuf)>, String> {
    match fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        _ => return Err("번역 기록 폴더를 읽을 수 없습니다.".into()),
    }
    fs::read_dir(root).map_err(|_| "번역 기록 폴더의 접근 권한을 확인하세요.")?;
    let digits = |name: &str, size| name.len() == size && name.bytes().all(|b| b.is_ascii_digit());
    let mut records = Vec::new();
    for year in dirs(root, |name| digits(name, 4)) {
        for month in dirs(&year, |name| digits(name, 2)) {
            for folder in dirs(&month, |name| !name.starts_with('.')) {
                if let Ok(mut meta) = read_meta(&folder.join(META)) {
                    if meta.sources.is_empty() && meta.caption_count > 0 {
                        // Older records only list; their files stay as they were written.
                        if let Ok((sources, speakers, count)) =
                            summarize_file(&folder.join(CAPTIONS))
                        {
                            (meta.sources, meta.speakers, meta.speaker_count) =
                                (sources, speakers, count);
                        }
                    }
                    meta.speakers
                        .iter_mut()
                        .for_each(Profile::refresh_generated_name);
                    records.push((meta, folder));
                }
            }
        }
    }
    records.sort_by(|(a, _), (b, _)| b.created_at_ms.cmp(&a.created_at_ms).then(a.id.cmp(&b.id)));
    Ok(records)
}

fn read_meta(path: &Path) -> io::Result<SessionMeta> {
    let info = path.symlink_metadata()?;
    if !info.is_file() || info.len() > MAX_META_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut meta: SessionMeta = serde_json::from_reader(BufReader::new(File::open(path)?))?;
    if meta.audio_bytes > 0 {
        meta.audio_bytes = recording_size(&path.with_file_name(AUDIO)).unwrap_or_default();
    }
    if !(1..=SCHEMA).contains(&meta.schema_version)
        || !valid_id(&meta.id)
        || (meta.caption_count == 0 && meta.audio_bytes == 0)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(meta)
}

fn read_record(meta: SessionMeta, folder: &Path) -> io::Result<Opened> {
    let path = folder.join(CAPTIONS);
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let reader = BufReader::new(File::open(path)?);
    let mut captions = reader
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect::<io::Result<Vec<ArchivedCaption>>>()?;
    if captions.len() != meta.caption_count {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for speaker in captions
        .iter_mut()
        .filter_map(|caption| caption.speaker.as_mut())
    {
        speaker.refresh_generated_name();
    }
    // Only the in-memory reader view changes. Keep the original ASR and
    // diagnostics in captions.jsonl, including on records from older builds.
    if meta.target == crate::recognition::Language::En {
        for row in &mut captions {
            if row.status == CaptionStatus::Final
                && let Some(amount) = crate::translation::amount::korean(&row.english)
            {
                row.english = amount.ko;
                row.korean = amount.en;
                continue;
            }
            if row.status == CaptionStatus::Untranslated
                && row.korean.is_empty()
                && row.reason == crate::translation::INVALID_ENGLISH
                && let Some(number) = crate::translation::spoken_number(&row.english)
            {
                row.korean = number;
                row.status = CaptionStatus::Final;
                row.reason.clear();
            }
            if let Some(display) = crate::translation::display_source(&row.english) {
                row.english = display;
            }
        }
    } else {
        for row in &mut captions {
            if let Some(amount) = crate::translation::amount::english(&row.english)
                && row.korean == amount.ko
            {
                row.english = amount.en;
            }
        }
    }
    let page_end = captions.len();
    Ok(Opened {
        meta,
        captions,
        page_end,
    })
}

fn save_record(root: &Path, save: Save) -> io::Result<(SessionMeta, PathBuf)> {
    if !valid_id(&save.id) || (save.captions.is_empty() && !save.include_audio) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let stamp =
        platform::session_timestamp(save.created_at_ms).ok_or(io::ErrorKind::InvalidInput)?;
    let month = root.join(&stamp[..4]).join(&stamp[5..7]);
    let mut parent = private_dir();
    parent.recursive(true).create(&month)?;
    let final_path = month.join(format!("{stamp}_번역_{}", save.id));
    if let Ok(meta) = read_meta(&final_path.join(META))
        && meta.id == save.id
    {
        return Ok((meta, final_path));
    }
    if final_path.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }

    let title = save
        .title
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(80)
        .collect::<String>();
    let source = save
        .include_audio
        .then(|| draft_path(root, &save.id).map(|p| p.join(AUDIO)))
        .transpose()?;
    let (sources, speakers, speaker_count) = summarize(
        save.captions
            .iter()
            .map(|caption| (caption.source, caption.speaker.as_ref())),
    );
    let meta = SessionMeta {
        target: save.target,
        audio_bytes: source
            .as_deref()
            .map(recording_size)
            .transpose()?
            .unwrap_or_default(),
        schema_version: SCHEMA,
        id: save.id,
        title: if title.trim().is_empty() {
            format!("{} {} 번역", &stamp[..10], &stamp[11..16].replace('-', ":"))
        } else {
            title
        },
        created_at_ms: save.created_at_ms,
        elapsed_ms: save.elapsed_ms,
        caption_count: save.captions.len(),
        sources,
        speakers,
        speaker_count,
    };
    // Keep interrupted audio copies inside the draft so discarding it removes them all.
    let staging_parent = match &source {
        Some(_) => draft_path(root, &meta.id)?,
        None => month,
    };
    let staging = staging_parent.join(format!(".{}.saving", Draft::start().id));
    private_dir().create(&staging)?;
    let result = (|| {
        if let Some(source) = source {
            let target = staging.join(AUDIO);
            private_dir().create(&target)?;
            for name in [RECORDING, TIMELINE] {
                // Keep the draft recoverable until the entire archive is published.
                write_file(&target.join(name), |out| {
                    io::copy(&mut File::open(source.join(name))?, out)?;
                    Ok(())
                })?;
            }
        }
        write_meta(&staging.join(META), &meta)?;
        write_file(&staging.join(CAPTIONS), |out| {
            for caption in &save.captions {
                let mut row = serde_json::to_value(caption)?;
                let fields = row.as_object_mut().unwrap();
                for (legacy, key) in [("english", "source_text"), ("korean", "target_text")] {
                    if let Some(text) = fields.remove(legacy) {
                        fields.insert(key.into(), text);
                    }
                }
                serde_json::to_writer(&mut *out, &row)?;
                writeln!(out)?;
            }
            Ok(())
        })?;
        write_file(&staging.join("번역.md"), |out| {
            write_markdown(out, &meta, &save.captions)
        })?;
        fs::rename(&staging, &final_path)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result?;
    let _ = remove_draft(root, &meta.id);
    Ok((meta, final_path))
}

fn write_meta(path: &Path, meta: &SessionMeta) -> io::Result<()> {
    write_file(path, |out| {
        serde_json::to_writer_pretty(&mut *out, meta)?;
        writeln!(out)
    })
}

fn write_file(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let file = private_file_options()
        .write(true)
        .create_new(true)
        .open(path)?;
    let mut out = BufWriter::new(file);
    write(&mut out)?;
    out.flush()?;
    out.get_ref().sync_all()
}

fn write_markdown(
    out: &mut impl Write,
    meta: &SessionMeta,
    captions: &[ArchivedCaption],
) -> io::Result<()> {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    writeln!(out, "# {}\n", escape(&meta.title))?;
    for row in captions {
        let seconds = row.at_ms.max(0) / 1000;
        let speaker = row
            .speaker
            .as_ref()
            .map_or("", |profile| profile.name.as_str());
        writeln!(
            out,
            "### {:02}:{:02}:{:02} {}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            escape(speaker)
        )?;
        if !row.korean.is_empty() {
            if row.status != CaptionStatus::Final {
                writeln!(out, "\n**확인 필요**")?;
            }
            writeln!(out, "\n{}", escape(&row.korean))?;
        }
        let display = if meta.target == crate::recognition::Language::En {
            crate::translation::display_source(&row.english)
        } else {
            crate::translation::amount::english(&row.english)
                .filter(|amount| amount.ko == row.korean)
                .map(|a| a.en)
        };
        let original = display.as_deref().unwrap_or(&row.english);
        if row.korean == original {
            continue;
        }
        writeln!(out)?;
        for line in original.lines() {
            writeln!(out, "> {}", escape(line))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/session_store.rs"]
mod tests;
