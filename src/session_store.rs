//! Local text archives. All filesystem work runs off the capture and UI lanes.

use crate::storage::{private_dir, private_file_options};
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
    captions::{ArchivedCaption, HISTORY_PAGE, HISTORY_STEP, HistoryAction},
    platform,
};

const SCHEMA: u32 = 1;
const META: &str = "session.json";
const CAPTIONS: &str = "captions.jsonl";
const MAX_META_BYTES: u64 = 16_384;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct SessionMeta {
    schema_version: u32,
    pub id: String,
    pub title: String,
    pub created_at_ms: u64,
    pub elapsed_ms: u64,
    pub caption_count: usize,
}

#[derive(Default)]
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
    pub id: String,
    pub title: String,
    pub created_at_ms: u64,
    pub elapsed_ms: u64,
    pub captions: Vec<ArchivedCaption>,
}

pub(crate) struct Opened {
    pub meta: SessionMeta,
    captions: Vec<ArchivedCaption>,
    page_end: usize,
}

impl Opened {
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
}

pub(crate) enum Change {
    Listed(Result<Vec<SessionMeta>, String>),
    Saved(Result<SessionMeta, String>),
    Opened(Result<Opened, String>),
    Revealed(Result<(), String>),
    Trashed(Result<String, String>),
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
                            read_record(meta.clone(), path)
                                .map_err(|_| "저장된 자막 파일을 읽지 못했습니다.".into())
                        }),
                ),
                Command::Reveal(id) => Change::Revealed(
                    locate(&id)
                        .filter(|(_, path)| path.symlink_metadata().is_ok_and(|info| info.is_dir()))
                        .ok_or_else(|| "선택한 기록의 폴더를 찾을 수 없습니다.".to_string())
                        .map(|(_, path)| platform::reveal_record(path)),
                ),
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
    if !move_to_trash(&resolved) {
        return Err(
            "기록을 휴지통으로 옮기지 못했습니다. 폴더 접근 권한을 확인한 뒤 다시 시도하세요."
                .into(),
        );
    }
    records.remove(index);
    Ok(())
}

fn archive_root() -> Result<PathBuf, String> {
    let directory = std::env::var_os("CUETHREAD_LIBRARY_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::storage::data_dir().map(|p| p.join("Library")));
    directory
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "번역 기록 폴더의 위치를 확인할 수 없습니다.".into())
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
                if let Ok(meta) = read_meta(&folder.join(META)) {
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
    let meta: SessionMeta = serde_json::from_reader(BufReader::new(File::open(path)?))?;
    if meta.schema_version != SCHEMA || !valid_id(&meta.id) || meta.caption_count == 0 {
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
    let captions = reader
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect::<io::Result<Vec<ArchivedCaption>>>()?;
    if captions.len() != meta.caption_count {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let page_end = captions.len();
    Ok(Opened {
        meta,
        captions,
        page_end,
    })
}

fn save_record(root: &Path, save: Save) -> io::Result<(SessionMeta, PathBuf)> {
    if !valid_id(&save.id) || save.captions.is_empty() {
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
    let meta = SessionMeta {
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
    };
    let staging = month.join(format!(".{}.saving", Draft::start().id));
    private_dir().create(&staging)?;
    let result = (|| {
        write_file(&staging.join(META), |out| {
            serde_json::to_writer_pretty(&mut *out, &meta)?;
            writeln!(out)
        })?;
        write_file(&staging.join(CAPTIONS), |out| {
            for caption in &save.captions {
                serde_json::to_writer(&mut *out, caption)?;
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
    result.map(|()| (meta, final_path))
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
            writeln!(out, "\n{}", escape(&row.korean))?;
        }
        writeln!(out)?;
        for line in row.english.lines() {
            writeln!(out, "> {}", escape(line))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/session_store.rs"]
mod tests;
