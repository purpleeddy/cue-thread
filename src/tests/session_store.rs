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
