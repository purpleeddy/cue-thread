use super::*;
use crate::links::{resolve_build, sync};

fn original() -> String {
    let mut body = "다운로드\r\n".to_owned();
    for name in asset_names() {
        body.push_str(&format!("[file]({BASE}/releases/download/{TAG}/{name}) · "));
    }
    for doc in ["guide", "platform"] {
        body.push_str(&format!(" [doc]({BASE}/blob/{TAG}/docs/{doc}.md)"));
    }
    body
}

#[test]
fn preview_apply_then_repeat_is_idempotent_and_preserves_line_endings() {
    let mut gh = Mock::default();
    let old = original();
    let release = published(&old);
    let updated = versioned(&old);
    gh.sync(release.clone());
    gh.manifest(&sums());
    sync(&mut gh, TAG, SHA, false).unwrap();
    gh.sync(release.clone());
    gh.manifest(&sums());
    gh.get(RELEASE, release);
    gh.manifest(&sums());
    let edit = json!({"body":updated});
    gh.expect("releases/7", Request::Patch(edit.clone()), edit);
    sync(&mut gh, TAG, SHA, true).unwrap();
    gh.sync(published(&updated));
    gh.manifest(&sums());
    sync(&mut gh, TAG, SHA, true).unwrap();
    gh.done();
}

#[test]
fn existing_hash_queries_change_in_place_and_body_text_is_preserved() {
    let mut gh = Mock::default();
    let text = format!("Plain URL {BASE}/releases/download/{TAG}/{}\n", BINARIES[1]);
    let old = versioned(&original()).replace(&digest(BINARIES[0].as_bytes())[..12], "0123456789ab");
    let release = published(&format!("{text}{old}"));
    gh.sync(release.clone());
    gh.manifest(&sums());
    gh.get(RELEASE, release);
    gh.manifest(&sums());
    let edit = json!({"body":format!("{text}{}",versioned(&original()))});
    gh.expect("releases/7", Request::Patch(edit.clone()), edit);
    sync(&mut gh, TAG, SHA, true).unwrap();
    gh.done();
}

#[test]
fn latest_resolves_pinned_commit_or_tag_and_rejects_conflicts() {
    let mut gh = Mock::default();
    gh.get("releases/latest", json!({"tag_name":TAG}));
    gh.get(RELEASE, published(&versioned(&original())));
    assert_eq!(
        resolve_build(&mut gh, "latest", "").unwrap(),
        (TAG.to_owned(), SHA.to_owned())
    );
    gh.get(RELEASE, published(&original()));
    gh.get("commits/v1.2.3", json!({"sha":OTHER}));
    assert_eq!(
        resolve_build(&mut gh, TAG, "").unwrap(),
        (TAG.to_owned(), OTHER.to_owned())
    );
    assert_eq!(
        resolve_build(&mut gh, TAG, SHA).unwrap(),
        (TAG.to_owned(), SHA.to_owned())
    );
    let conflict = versioned(&original()).replacen(SHA, OTHER, 1);
    gh.get(RELEASE, published(&conflict));
    assert!(resolve_build(&mut gh, TAG, "").is_err());
    assert!(resolve_build(&mut gh, "../tag", "").is_err());
    assert!(sync(&mut gh, TAG, "invalid", true).is_err());
    gh.get(&format!("commits/{SHA}"), json!({"sha":OTHER}));
    assert!(sync(&mut gh, TAG, SHA, true).is_err());
    gh.done();
}

#[test]
fn wrong_release_metadata_cannot_be_used_to_build_links() {
    let mut gh = Mock::default();
    for (field, value) in [
        ("draft", json!(true)),
        ("prerelease", json!(true)),
        ("tag_name", json!("v1.2.4")),
        ("html_url", json!("https://example.invalid")),
        ("assets", json!([])),
    ] {
        let mut release = published(&original());
        release[field] = value;
        gh.sync(release);
        assert!(sync(&mut gh, TAG, SHA, true).is_err());
    }
    for (field, value) in [
        ("name", json!(BINARIES[1])),
        ("state", json!("pending")),
        ("size", json!(0)),
        ("browser_download_url", json!("https://example.invalid")),
        ("digest", json!(format!("sha256:{}", "A".repeat(64)))),
    ] {
        let mut release = published(&original());
        release["assets"][0][field] = value;
        gh.sync(release);
        assert!(sync(&mut gh, TAG, SHA, true).is_err());
    }
    gh.done();
}

#[test]
fn manifest_must_match_size_own_hash_and_all_four_files() {
    let mut gh = Mock::default();
    let release = published(&original());
    gh.sync(release.clone());
    gh.manifest(&sums().chars().rev().collect::<String>());
    assert!(
        sync(&mut gh, TAG, SHA, true)
            .unwrap_err()
            .to_string()
            .contains("GitHub's digest")
    );
    let mut edited = release.clone();
    edited["assets"][4]["size"] = json!(1);
    gh.sync(edited);
    gh.manifest(&sums());
    assert!(sync(&mut gh, TAG, SHA, true).is_err());
    let mut edited = release.clone();
    edited["assets"][0]["digest"] = json!(format!("sha256:{}", "a".repeat(64)));
    gh.sync(edited);
    gh.manifest(&sums());
    assert!(sync(&mut gh, TAG, SHA, true).is_err());
    let manifest = format!("{}{}", sums(), sums());
    let mut edited = release;
    edited["assets"][4]["size"] = json!(manifest.len());
    edited["assets"][4]["digest"] = json!(format!("sha256:{}", digest(manifest.as_bytes())));
    gh.sync(edited);
    gh.manifest(&manifest);
    assert!(sync(&mut gh, TAG, SHA, true).is_err());
    gh.done();
}

#[test]
fn reject_ambiguous_or_missing_markdown_destinations() {
    let mut gh = Mock::default();
    for body in [
        original().repeat(2),
        original().replace("guide.md", "other.md"),
        original().replace("platform.md", "platform.md?wrong"),
        original().replace(BINARIES[1], "different.exe"),
        original().replace(BINARIES[0], &format!("{}?v=invalid", BINARIES[0])),
    ] {
        gh.sync(published(&body));
        gh.manifest(&sums());
        assert!(sync(&mut gh, TAG, SHA, true).is_err());
    }
    gh.done();
}

#[test]
fn apply_rechecks_metadata_and_manifest_and_checks_returned_body() {
    let mut gh = Mock::default();
    let original = published(&original());
    for field in ["id", "body", "tag_name", "draft", "prerelease"] {
        gh.sync(original.clone());
        gh.manifest(&sums());
        let mut current = original.clone();
        current[field] = json!("changed");
        gh.get(RELEASE, current);
        assert!(sync(&mut gh, TAG, SHA, true).is_err());
    }
    gh.sync(original.clone());
    gh.manifest(&sums());
    gh.get(RELEASE, original.clone());
    gh.manifest("changed");
    assert!(sync(&mut gh, TAG, SHA, true).is_err());
    gh.sync(original.clone());
    gh.manifest(&sums());
    gh.get(RELEASE, original.clone());
    gh.manifest(&sums());
    let next = versioned(original["body"].as_str().unwrap());
    gh.expect(
        "releases/7",
        Request::Patch(json!({"body":next})),
        json!({"body":"wrong"}),
    );
    assert!(
        sync(&mut gh, TAG, SHA, true)
            .unwrap_err()
            .to_string()
            .contains("different release body")
    );
    gh.done();
}
