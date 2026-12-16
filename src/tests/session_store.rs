use super::*;
use crate::{captions::CaptionStatus, live::InputSource};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

struct TestDirectory(PathBuf);

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn saved_caption(index: i64) -> ArchivedCaption {
    ArchivedCaption {
        id: index.to_string(),
        source: InputSource::System,
        speaker: None,
        at_ms: index * 1_000,
        end_ms: index * 1_000 + 800,
        english: "Does this work?".into(),
        korean: "이렇게 하면 되나요?".into(),
        status: CaptionStatus::Final,
        reason: String::new(),
    }
}

#[test]
fn archive_keeps_both_languages_and_reopens_older_captions() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-library-test-{}", draft.id)));
    let sample = |title: &str| Save {
        id: draft.id.clone(),
        title: title.to_string(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms: 130_000,
        include_audio: false,
        captions: (0..130).map(saved_caption).collect(),
    };
    let (written, path) = save_record(&parent.0, sample("테스트 번역")).unwrap();
    let (same, same_path) = save_record(&parent.0, sample("중복 저장 요청")).unwrap();
    assert_eq!(same_path, path);
    assert_eq!(same.title, written.title);
    assert_eq!(read_index(&parent.0).unwrap().len(), 1);
    #[cfg(unix)]
    assert_eq!(
        path.join(META).metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let markup = fs::read_to_string(path.join("번역.md")).unwrap();
    assert!(markup.contains("이렇게 하면 되나요?\n\n> Does this work?"));

    let mut opened = read_record(written, &path).unwrap();
    assert_eq!(opened.page().0[0].id, "10");
    opened.seek(0);
    assert_eq!(opened.page().0[0].id, "0");
    opened.seek(129_500);
    assert_eq!(opened.page().0[0].id, "10");
    assert_eq!(opened.captions().len(), 130);
    opened.navigate(HistoryAction::Older);
    assert_eq!(opened.page().0[0].id, "0");
    opened.navigate(HistoryAction::Latest);
    assert_eq!(opened.page().0.last().unwrap().end_ms, 129_800);
}

#[test]
fn trash_moves_only_the_selected_archive_and_preserves_failed_moves() {
    let draft = Draft::start();
    let parent =
        TestDirectory(std::env::temp_dir().join(format!("cue-library-trash-{}", draft.id)));
    let root = parent.0.join("library");
    let save = |id: &str| {
        save_record(
            &root,
            Save {
                id: id.to_string(),
                title: "번역 기록".into(),
                created_at_ms: draft.created_at_ms,
                elapsed_ms: 1_000,
                include_audio: false,
                captions: vec![saved_caption(0)],
            },
        )
        .unwrap()
    };
    let (selected, path) = save("a10");
    let (other, other_path) = save("b20");
    let mut records = read_index(&root).unwrap();
    assert!(
        trash_record(&root, &mut records, "unknown", |_| panic!(
            "unknown archive"
        ))
        .is_err()
    );
    assert!(trash_record(&root, &mut records, &selected.id, |_| false).is_err());
    assert_eq!(records.len(), 2);

    let trashed = parent.0.join("trashed");
    fs::write(path.join("recording.wav"), b"optional recording").unwrap();
    trash_record(&root, &mut records, &selected.id, |folder| {
        fs::rename(folder, &trashed).is_ok()
    })
    .unwrap();
    assert!(!path.exists());
    assert!(trashed.join("recording.wav").is_file());
    assert!(trashed.join(CAPTIONS).is_file());
    assert!(other_path.join(CAPTIONS).is_file());
    assert_eq!(records[0].0.id, other.id);
    assert_eq!(read_index(&root).unwrap().len(), 1);
}

fn audio_draft(root: &Path, draft: &Draft) -> PathBuf {
    let audio = draft_path(root, &draft.id).unwrap().join(AUDIO);
    fs::create_dir_all(&audio).unwrap();
    fs::write(audio.join(RECORDING), b"opus").unwrap();
    fs::write(audio.join(TIMELINE), b"{}").unwrap();
    audio
}

fn audio_save(draft: &Draft) -> Save {
    Save {
        id: draft.id.clone(),
        title: "Test session".into(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms: 1_000,
        captions: vec![saved_caption(0)],
        include_audio: true,
    }
}

#[test]
fn trash_audio_preserves_captions_and_updates_index_only_after_success() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-audio-{}", draft.id)));
    let root = &parent.0;
    let source = audio_draft(root, &draft);
    fs::write(source.join("other"), b"ignore").unwrap();
    let (meta, path) = save_record(root, audio_save(&draft)).unwrap();
    assert_eq!(meta.audio_bytes, 4);
    assert!(!source.parent().unwrap().exists());
    assert!(!path.join(AUDIO).join("other").exists());
    #[cfg(unix)]
    assert_eq!(
        path.join(AUDIO)
            .join(RECORDING)
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let mut records = read_index(root).unwrap();
    assert!(trash_audio(root, &mut records, &draft.id, |_| false).is_err());
    assert_eq!(records[0].0.audio_bytes, 4);
    assert_eq!(read_index(root).unwrap()[0].0.audio_bytes, 4);
    let trashed = root.join("trashed");
    let updated = trash_audio(root, &mut records, &draft.id, |audio| {
        fs::rename(audio, &trashed).is_ok()
    })
    .unwrap();
    assert_eq!(updated.audio_bytes, 0);
    assert_eq!(records[0].0.audio_bytes, 0);
    assert_eq!(read_index(root).unwrap()[0].0.audio_bytes, 0);
    assert_eq!(fs::read(trashed.join(RECORDING)).unwrap(), b"opus");
    assert!(trashed.join(TIMELINE).is_file());
    assert_eq!(read_record(updated, &path).unwrap().captions().len(), 1);
    assert!(path.join("번역.md").is_file());
}

#[test]
fn audio_only_archive_survives_retry_and_moves_as_a_unit() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-only-{}", draft.id)));
    let root = &parent.0;
    let audio = audio_draft(root, &draft);
    let save = || Save {
        captions: vec![],
        ..audio_save(&draft)
    };
    fs::remove_file(audio.join(TIMELINE)).unwrap();
    assert!(save_record(root, save()).is_err());
    assert!(audio.join(RECORDING).exists());
    assert!(read_index(root).unwrap().is_empty());
    fs::write(audio.join(TIMELINE), b"{}").unwrap();
    let (meta, path) = save_record(root, save()).unwrap();
    let mut opened = read_record(meta, &path).unwrap();
    opened.seek(500);
    assert!(opened.page().0.is_empty());
    let mut records = read_index(root).unwrap();
    assert!(trash_audio(root, &mut records, &draft.id, |_| panic!("must keep audio")).is_err());
    let trashed = root.join("trashed");
    trash_record(root, &mut records, &draft.id, |folder| {
        fs::rename(folder, &trashed).is_ok()
    })
    .unwrap();
    assert!(trashed.join(AUDIO).join(RECORDING).is_file());
    assert!(read_index(root).unwrap().is_empty());
}

#[test]
fn omitting_audio_discards_the_draft_and_legacy_metadata_still_opens() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-omit-{}", draft.id)));
    let root = &parent.0;
    let source = audio_draft(root, &draft);
    let (meta, path) = save_record(
        root,
        Save {
            include_audio: false,
            ..audio_save(&draft)
        },
    )
    .unwrap();
    assert_eq!(meta.audio_bytes, 0);
    assert!(!path.join(AUDIO).exists());
    assert!(!source.exists());
    let mut legacy = serde_json::to_value(&meta).unwrap();
    legacy.as_object_mut().unwrap().remove("audio_bytes");
    fs::write(path.join(META), serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert_eq!(read_index(root).unwrap()[0].0.audio_bytes, 0);
}

#[cfg(unix)]
#[test]
fn draft_paths_reject_traversal_and_symlinked_directories() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-link-{}", draft.id)));
    let root = &parent.0;
    fs::create_dir_all(root.join(&draft.id)).unwrap();
    std::os::unix::fs::symlink(root, root.join(".drafts")).unwrap();
    assert!(remove_draft(root, &draft.id).is_err());
    assert!(root.join(&draft.id).exists());
    assert!(draft_path(root, "../").is_err());
    assert!(save_record(root, audio_save(&draft)).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_finds_unfinished_recordings_and_skips_invalid_drafts() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-recover-{}", draft.id)));
    let root = &parent.0;
    audio_draft(root, &Draft::start());
    let audio = draft_path(root, &draft.id).unwrap().join(AUDIO);
    fs::create_dir_all(&audio).unwrap();
    let mut writer = crate::recording::Writer::new(&audio, 1).unwrap();
    writer.push(0, 0, &[123; 16000]).unwrap();
    drop(writer);
    let found = recoverable_in(root);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, draft.id);
    assert_eq!(found[0].created_at_ms, draft.created_at_ms);
    remove_draft(root, &draft.id).unwrap();
    assert!(recoverable_in(root).is_empty());
}
