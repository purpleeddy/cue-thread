use super::*;
use crate::prepare::{check_source, pending_draft, publish, release_body};

fn draft(root: &Path) -> Value {
    json!({
        "id":7,"draft":true,"prerelease":false,"target_commitish":"main",
        "tag_name":TAG,"name":"CueThread 1.2.3","assets":[],"body":release_body(root,TAG,TAG).unwrap()
    })
}

#[test]
fn source_requires_tag_main_cargo_and_app_version_agreement() {
    let dir = directory();
    let root = dir.path();
    let mut gh = Mock::default();
    gh.source();
    check_source(root, &mut gh, TAG, SHA).unwrap();
    for tag in ["main", "v0.0.0", "v1.2.3-beta", "v1.2", "../tag", "v1..3"] {
        assert!(check_source(root, &mut gh, tag, SHA).is_err());
    }
    for sha in ["", "short", &SHA.to_uppercase()] {
        assert!(check_source(root, &mut gh, TAG, sha).is_err());
    }
    gh.get("commits/heads/main", json!({"sha":OTHER}));
    assert!(check_source(root, &mut gh, TAG, SHA).is_err());
    gh.get("commits/heads/main", json!({"sha":SHA}));
    gh.get("commits/tags/v1.2.3", json!({"sha":OTHER}));
    assert!(check_source(root, &mut gh, TAG, SHA).is_err());
    write(
        &root.join("support/Info.plist"),
        r#"<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>0.0.0</string></dict></plist>"#,
    );
    assert!(check_source(root, &mut gh, TAG, SHA).is_err());
    gh.done();
}

#[test]
fn published_duplicate_or_modified_drafts_are_never_overwritten() {
    let dir = directory();
    let root = dir.path();
    let mut gh = Mock::default();
    let clean = draft(root);
    for (field, value) in [
        ("draft", json!(false)),
        ("prerelease", json!(true)),
        ("assets", json!([{}])),
        ("name", json!("manual")),
        ("body", json!("edited")),
        ("target_commitish", json!(OTHER)),
    ] {
        let mut changed = clean.clone();
        changed[field] = value;
        gh.expect(INDEX, Request::Pages, json!([[], [changed]]));
        assert!(publish(root, &mut gh, TAG, SHA).is_err());
    }
    gh.expect(INDEX, Request::Pages, json!([[clean], [clean]]));
    assert!(pending_draft(root, &mut gh, TAG).is_err());
    assert!(!root.join("packages").join(SUMS).exists());
    gh.done();
}

#[test]
fn draft_is_rechecked_after_packaging_before_upload() {
    let dir = directory();
    let root = dir.path();
    let mut gh = Mock::default();
    let mut existing = draft(root);
    gh.expect(INDEX, Request::Pages, json!([[existing]]));
    existing["body"] = json!("manually edited");
    gh.get("releases/7", existing);
    assert!(
        publish(root, &mut gh, TAG, SHA)
            .unwrap_err()
            .to_string()
            .contains("before upload")
    );
    gh.done();
}

fn create_draft(gh: &mut Mock, body: &str, response: Value) {
    gh.expect(INDEX, Request::Pages, json!([]));
    gh.expect(
        "releases",
        Request::Post(json!({
            "tag_name":TAG,"target_commitish":SHA,"name":"CueThread 1.2.3","body":body,"draft":true
        })),
        response,
    );
}

fn created(body: &str) -> Value {
    json!({
        "id":7,"tag_name":TAG,"target_commitish":SHA,"name":"CueThread 1.2.3",
        "body":body,"draft":true,"prerelease":false,"assets":[]
    })
}

fn new_upload(gh: &mut Mock, body: &str, current: Value) {
    create_draft(gh, body, created(body));
    gh.0.push_back(Step::Upload);
    gh.get("releases/7", current);
}

#[test]
fn malformed_created_draft_stops_before_upload() {
    let dir = directory();
    let root = dir.path();
    let mut gh = Mock::default();
    let body = versioned(&release_body(root, TAG, TAG).unwrap());
    let mut response = created(&body);
    response["target_commitish"] = json!(OTHER);
    create_draft(&mut gh, &body, response);
    assert!(
        publish(root, &mut gh, TAG, SHA)
            .unwrap_err()
            .to_string()
            .contains("before upload")
    );
    gh.done();
}

#[test]
fn incomplete_changed_or_mismatched_packages_stop_before_publish() {
    for variant in 0..7 {
        let dir = directory();
        let root = dir.path();
        let mut gh = Mock::default();
        let body = versioned(&release_body(root, TAG, TAG).unwrap());
        let mut current = created(&body);
        current["assets"] = assets();
        match variant {
            0 => {
                current["assets"].as_array_mut().unwrap().pop();
            }
            1 => current["assets"][0]["digest"] = json!("sha256:changed"),
            2 => current["assets"][1]["state"] = json!("pending"),
            3 => current["body"] = json!("changed"),
            4 => current["prerelease"] = json!(true),
            5 => current["draft"] = json!(false),
            _ => current["target_commitish"] = json!(OTHER),
        }
        new_upload(&mut gh, &body, current);
        assert!(
            publish(root, &mut gh, TAG, SHA)
                .unwrap_err()
                .to_string()
                .contains("digests")
        );
        gh.done();
    }
}

#[test]
fn stale_main_after_upload_blocks_publication() {
    let dir = directory();
    let root = dir.path();
    let mut gh = Mock::default();
    let body = versioned(&release_body(root, TAG, TAG).unwrap());
    let mut current = created(&body);
    current["assets"] = assets();
    new_upload(&mut gh, &body, current);
    gh.get("commits/heads/main", json!({"sha":OTHER}));
    assert!(
        publish(root, &mut gh, TAG, SHA)
            .unwrap_err()
            .to_string()
            .contains("main commit")
    );
    gh.done();
}

#[test]
fn new_and_exact_empty_drafts_require_a_verified_post_upload_release() {
    for reuse in [false, true] {
        let dir = directory();
        let root = dir.path();
        let mut gh = Mock::default();
        let mut current = draft(root);
        let body = versioned(current["body"].as_str().unwrap());
        if reuse {
            gh.expect(
                INDEX,
                Request::Pages,
                json!([[{"tag_name":"v0.0.1"}],[current]]),
            );
            gh.get("releases/7", current.clone());
            gh.0.push_back(Step::Upload);
            current["assets"] = assets();
            gh.get("releases/7", current);
        } else {
            current["body"] = json!(body);
            current["assets"] = assets();
            current["target_commitish"] = json!(SHA);
            new_upload(&mut gh, &body, current);
        }
        gh.source();
        gh.expect(
            "releases/7",
            Request::Patch(json!({"draft":false,"body":body,"target_commitish":SHA})),
            json!({}),
        );
        gh.sync(published(&body));
        gh.manifest(&sums());
        publish(root, &mut gh, TAG, SHA).unwrap();
        gh.done();
    }
}
