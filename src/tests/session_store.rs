use super::*;
use crate::{captions::Captions, live::InputSource};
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
        target: Default::default(),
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
fn library_rows_know_the_inputs_heard_and_the_speakers_heard_most() {
    use crate::speakers::Profile;

    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-faces-{}", draft.id)));
    let speaker = |id: &str, name: &str| Profile {
        id: id.into(),
        name: name.into(),
        avatar: id.len() as u8,
        color: 1,
    };
    // A speaks most, C and D tie and keep their order, B once, then a caption without a speaker.
    let voices = [
        ("a", "A"),
        ("c", "C"),
        ("a", "A"),
        ("d", "D"),
        ("b", "B"),
        ("c", "C"),
    ]
    .into_iter()
    .chain([("d", "D"), ("a", "다시 이름 붙인 A")]);
    let mut captions = voices
        .enumerate()
        .map(|(index, (id, name))| ArchivedCaption {
            source: InputSource::Microphone,
            speaker: Some(speaker(id, name)),
            ..saved_caption(index as i64)
        })
        .collect::<Vec<_>>();
    captions.push(saved_caption(8));
    let save = Save {
        target: Default::default(),
        id: draft.id.clone(),
        title: String::new(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms: 9_000,
        include_audio: false,
        captions,
    };
    let (meta, path) = save_record(&parent.0, save).unwrap();
    fn faces(meta: &SessionMeta) -> (Vec<InputSource>, Vec<String>, usize) {
        let ids = meta.speakers.iter().map(|face| face.id.clone()).collect();
        (meta.sources.clone(), ids, meta.speaker_count)
    }
    let expected = (
        vec![InputSource::System, InputSource::Microphone],
        vec!["a".to_string(), "c".into(), "d".into()],
        4,
    );
    assert_eq!(faces(&meta), expected);
    assert_eq!(meta.speakers[0].name, "다시 이름 붙인 A");
    assert_eq!(faces(&read_index(&parent.0).unwrap()[0].0), expected);

    // A record written before the summary existed lists the same, and its file is left alone.
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join(META)).unwrap()).unwrap();
    for key in ["sources", "speakers", "speaker_count"] {
        legacy.as_object_mut().unwrap().remove(key);
    }
    fs::remove_file(path.join(META)).unwrap();
    write_file(&path.join(META), |out| {
        Ok(serde_json::to_writer(out, &legacy)?)
    })
    .unwrap();
    let before = fs::read(path.join(META)).unwrap();
    assert_eq!(faces(&read_index(&parent.0).unwrap()[0].0), expected);
    assert_eq!(fs::read(path.join(META)).unwrap(), before);
}

#[test]
fn earlier_nicknames_open_in_todays_words_and_their_files_stay_as_written() {
    use crate::speakers::Profile;

    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-names-{}", draft.id)));
    let speaker = |id: &str, name: &str, avatar| Profile {
        id: id.into(),
        name: name.into(),
        avatar,
        color: 0,
    };
    let captions = [
        speaker("1", "은빛 물고기", 7),
        speaker("2", "은빛 고양이", 7),
        speaker("3", "화창한 선인장", 7),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, voice)| ArchivedCaption {
        speaker: Some(voice),
        ..saved_caption(index as i64)
    })
    .collect();
    let save = Save {
        target: Default::default(),
        id: draft.id.clone(),
        title: String::new(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms: 3_000,
        include_audio: false,
        captions,
    };
    let (meta, path) = save_record(&parent.0, save).unwrap();
    let files = [META, CAPTIONS].map(|name| fs::read(path.join(name)).unwrap());
    // Only a name made from the earlier words for that avatar changes.
    let expected = ["화창한 선인장", "은빛 고양이", "화창한 선인장"];
    let opened = read_record(meta, &path).unwrap();
    let names = opened
        .captions()
        .iter()
        .map(|caption| caption.speaker.as_ref().unwrap().name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, expected);
    let listed = read_index(&parent.0).unwrap().remove(0).0;
    let names = listed
        .speakers
        .iter()
        .map(|face| face.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, expected);
    assert_eq!(
        files,
        [META, CAPTIONS].map(|name| fs::read(path.join(name)).unwrap())
    );
}

#[test]
fn saved_history_and_markdown_pair_korean_only_with_the_corrected_english() {
    use std::time::{Duration, Instant};

    let mut captions = Captions::default();
    let now = Instant::now();
    for (index, result) in [
        Err("연결 실패".into()),
        Ok("50이었습니다.".into()),
        Ok("15였습니다.".into()),
        Ok("40이었습니다.".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let id = index as u64 + 1;
        let start = index as i64 * 2000;
        let at = now + Duration::from_millis(start as u64);
        let ready = at + Duration::from_secs(1);
        // The last row has a review warning but no superseded preview.
        if index < 3 {
            captions.ingest(
                id,
                start,
                start + 1000,
                false,
                "It was 15.",
                vec![],
                false,
                at,
            );
            let preview = captions.next_translation(ready).unwrap();
            assert!(captions.translated(&preview, Ok("15였습니다.".into())));
        }
        captions.ingest(
            id,
            start,
            start + 1200,
            true,
            "It was 50.",
            vec![],
            false,
            ready,
        );
        let correction = captions.next_translation(ready).unwrap();
        assert!(captions.translated(&correction, result));
    }
    captions.stop();

    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-correction-{}", draft.id)));
    let save = Save {
        target: Default::default(),
        id: draft.id,
        title: "수정된 자막".into(),
        created_at_ms: draft.created_at_ms,
        elapsed_ms: 8000,
        include_audio: false,
        captions: captions.archive(),
    };
    let (meta, path) = save_record(&parent.0, save).unwrap();
    let opened = read_record(meta, &path).unwrap();
    let rows = opened.captions();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row.english == "It was 50."));
    assert!(rows[0].korean.is_empty());
    assert!(rows[0].status == CaptionStatus::Untranslated);
    assert!(rows[0].reason.contains("연결 실패"));
    assert_eq!(rows[1].korean, "50이었습니다.");
    assert!(rows[1].status == CaptionStatus::Final);
    assert!(rows[2].korean.is_empty());
    assert!(rows[2].status == CaptionStatus::Untranslated);
    assert!(!rows[2].reason.is_empty());
    assert_eq!(rows[3].korean, "40이었습니다.");
    assert!(rows[3].status == CaptionStatus::Uncertain);

    let markup = fs::read_to_string(path.join("번역.md")).unwrap();
    assert_eq!(markup.matches("> It was 50.").count(), 4);
    assert!(!markup.contains("15였습니다."));
    assert!(markup.contains("50이었습니다.\n\n> It was 50."));
    assert_eq!(markup.matches("**확인 필요**").count(), 1);
    assert!(markup.contains("**확인 필요**\n\n40이었습니다.\n\n> It was 50."));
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
                target: Default::default(),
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
    let error = trash_record(&root, &mut records, &selected.id, |_| false).unwrap_err();
    assert!(error.contains("휴지통") && error.contains(FILE_MANAGER));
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
        target: Default::default(),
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
    let error = trash_audio(root, &mut records, &draft.id, |_| false).unwrap_err();
    assert!(error.contains("휴지통") && error.contains(FILE_MANAGER));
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
fn failed_metadata_update_does_not_claim_the_recording_failed_to_move() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-meta-{}", draft.id)));
    let root = &parent.0;
    audio_draft(root, &draft);
    let (_, folder) = save_record(root, audio_save(&draft)).unwrap();
    let mut records = read_index(root).unwrap();
    let error = trash_audio(root, &mut records, &draft.id, |audio| {
        fs::rename(audio, root.join("trashed")).unwrap();
        // Make just the final metadata rename fail, without changing permissions.
        fs::rename(folder.join(META), folder.join("original.json")).unwrap();
        fs::create_dir(folder.join(META)).unwrap();
        true
    })
    .unwrap_err();
    assert!(error.contains("휴지통으로 옮겼지만") && error.contains("기록 정보"));
    assert_eq!(records[0].0.audio_bytes, 0);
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
    // Without captions nothing says which inputs were heard or who spoke.
    assert!(meta.sources.is_empty() && meta.speakers.is_empty() && meta.speaker_count == 0);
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

#[test]
fn reverse_archives_use_text_roles_and_legacy_archives_open_as_korean() {
    use crate::recognition::Language;
    let draft = Draft::start();
    let dir = tempfile::tempdir().unwrap();
    let row = ArchivedCaption {
        english: "I'm ready.".into(),
        korean: "I'm ready.".into(),
        ..saved_caption(0)
    };
    let (meta, path) = save_record(
        dir.path(),
        Save {
            id: draft.id,
            created_at_ms: draft.created_at_ms,
            elapsed_ms: 1000,
            include_audio: false,
            title: "English".into(),
            target: Language::En,
            captions: vec![row],
        },
    )
    .unwrap();
    let fields: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join(CAPTIONS)).unwrap()).unwrap();
    assert_eq!(fields["target_text"], "I'm ready.");
    assert_eq!(fields["source_text"], fields["target_text"]);
    assert_eq!(
        fs::read_to_string(path.join("번역.md"))
            .unwrap()
            .matches("I'm ready.")
            .count(),
        1
    );
    let current = read_meta(&path.join(META)).unwrap();
    assert_eq!(current.target, Language::En);
    assert_eq!(
        read_record(current, &path).unwrap().captions()[0].korean,
        "I'm ready."
    );
    let mut legacy = serde_json::to_value(meta).unwrap();
    legacy["schema_version"] = 1.into();
    legacy.as_object_mut().unwrap().remove("target");
    fs::write(path.join(META), legacy.to_string()).unwrap();
    fs::write(
        path.join(CAPTIONS),
        serde_json::to_vec(&saved_caption(0)).unwrap(),
    )
    .unwrap();
    let previous = read_meta(&path.join(META)).unwrap();
    assert_eq!(previous.target, Language::Ko);
    assert_eq!(
        read_record(previous, &path).unwrap().captions()[0].korean,
        "이렇게 하면 되나요?"
    );
}

#[test]
fn english_history_displays_numbers_without_rewriting_saved_recognition() {
    let draft = Draft::start();
    let parent = TestDirectory(std::env::temp_dir().join(format!("cue-numbers-{}", draft.id)));
    let mut number = saved_caption(1);
    number.english = "십육.".into();
    number.korean.clear();
    number.status = CaptionStatus::Untranslated;
    number.reason = crate::translation::INVALID_ENGLISH.into();
    let mut version = saved_caption(0);
    version.english = "현재 정식 다운로드는 영점 일점 일 버전입니다.".into();
    version.korean = "The current official download is version 0.1.1.".into();
    let (meta, path) = save_record(
        &parent.0,
        Save {
            target: crate::recognition::Language::En,
            id: draft.id,
            title: "숫자".into(),
            created_at_ms: draft.created_at_ms,
            elapsed_ms: 2000,
            include_audio: false,
            captions: vec![version, number],
        },
    )
    .unwrap();
    let before = fs::read_to_string(path.join(CAPTIONS)).unwrap();
    assert!(before.contains("영점 일점 일") && before.contains("십육."));
    let opened = read_record(meta, &path).unwrap();
    let rows = opened.page().0;
    assert_eq!(rows[0].english, "현재 정식 다운로드는 0.1.1 버전입니다.");
    assert_eq!(rows[1].korean, "16");
    assert_eq!(rows[1].english, "16");
    assert!(rows[1].status == CaptionStatus::Final && rows[1].reason.is_empty());
    assert_eq!(before, fs::read_to_string(path.join(CAPTIONS)).unwrap());
}
