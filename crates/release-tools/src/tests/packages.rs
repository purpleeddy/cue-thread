use super::*;
use crate::prepare::{prepare, release_body, verify_build};
use std::process::Command;

#[test]
fn checksums_and_document_links_use_pinned_source_and_one_download_section() {
    let dir = directory();
    let root = dir.path();
    let (body, hashes) = prepare(root, TAG, SHA).unwrap();
    assert!(body.starts_with(&format!("{NOTES}\n\n## 다운로드")));
    assert_eq!(body.matches("## 다운로드").count(), 1);
    assert_eq!(hashes.len(), 5);
    for (name, hash) in hashes {
        assert!(body.contains(&format!("/{TAG}/{name}?v={}", &hash[..12])));
    }
    for doc in ["guide.md", "platform.md"] {
        assert!(body.contains(&format!("/blob/{SHA}/docs/{doc}")));
    }
    let path = root.join("packages").join(SUMS);
    assert_eq!(fs::read_to_string(&path).unwrap(), sums());
    write(&path, b"keep");
    assert!(prepare(root, TAG, SHA).is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn release_body_is_identical_for_lf_and_crlf_checkouts() {
    let dir = directory();
    let root = dir.path();
    let template = root.join(".github/packaging/release.md");
    let notes = root.join(".github/release-notes/v1.2.3.md");
    let lf = fs::read_to_string(&template).unwrap().replace("\r\n", "\n");
    write(&template, &lf);
    let expected = release_body(root, TAG, SHA).unwrap();
    assert!(!expected.contains('\r'));
    for (template_eol, notes_eol) in [("\r\n", "\n"), ("\n", "\r\n"), ("\r\n", "\r\n")] {
        write(&template, lf.replace('\n', template_eol));
        write(&notes, NOTES.replace('\n', notes_eol));
        assert_eq!(release_body(root, TAG, SHA).unwrap(), expected);
    }
}

#[test]
fn missing_empty_duplicate_or_invalid_notes_stop_before_manifest_creation() {
    let dir = directory();
    let root = dir.path();
    assert!(prepare(root, "v99999.0.0", SHA).is_err());
    assert!(release_body(root, "../tag", SHA).is_err());
    assert!(release_body(root, TAG, "untrusted").is_err());
    for notes in [
        "   ",
        "## 변경 사항\n\n## 다운로드",
        "## 변경 사항\r\n## 다운로드\r\n",
    ] {
        write(&root.join(".github/release-notes/v1.2.3.md"), notes);
        assert!(prepare(root, TAG, SHA).is_err());
        assert!(!root.join("packages").join(SUMS).exists());
    }
}

#[test]
fn corruption_missing_package_and_checksum_mismatch_stop_manifest_creation() {
    for variant in 0..4 {
        let dir = directory();
        let root = dir.path();
        let artifact = root.join("packages").join(BINARIES[3]);
        match variant {
            0 => write(&artifact, b"changed"),
            1 => write(&artifact, b""),
            2 => fs::remove_file(&artifact).unwrap(),
            _ => write(
                &root.join(format!("packages/{}.sha256", BINARIES[3])),
                b"bogus",
            ),
        }
        assert!(prepare(root, TAG, SHA).is_err());
        assert!(!root.join("packages").join(SUMS).exists());
    }
}

#[cfg(unix)]
#[test]
fn package_and_sidecar_symlinks_are_never_trusted() {
    use std::os::unix::fs::symlink;
    for suffix in ["", ".sha256"] {
        let dir = directory();
        let root = dir.path();
        let artifact = root.join(format!("packages/{}{suffix}", BINARIES[0]));
        let original = root.join("original");
        fs::rename(&artifact, &original).unwrap();
        symlink(original, &artifact).unwrap();
        assert!(prepare(root, TAG, SHA).is_err());
        assert!(!root.join("packages").join(SUMS).exists());
    }
}

// Test real ancestor and NUL-delimited path checks in a disposable repository.
fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("no-user-config"))
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.hooksPath=no-hooks",
            "-c",
            "init.templateDir=",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path) -> String {
    git(root, &["add", "--all"]);
    git(root, &["commit", "-qm", "fixture"]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn build_reuse_checks_ancestry_and_all_package_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let recipe = root.join(".github/workflows/build.yml");
    let old = "on:\n  push:\n    branches: [main]\njobs: {}\n";
    let new = old.replace(
        "jobs:",
        "    paths-ignore:\n      - 'docs/**'\n      - 'README.md'\njobs:",
    );
    write(&recipe, old);
    let initial = commit(root);
    write(&recipe, &new);
    write(&root.join("docs/guide.md"), "updated");
    write(&root.join("crates/release-tools/src/prepare.rs"), "tool");
    write(&root.join(".github/release-notes/v1.2.3.md"), NOTES);
    let allowed = commit(root);
    verify_build(root, &initial, &allowed).unwrap();
    assert!(verify_build(root, &allowed, &initial).is_err());
    assert!(verify_build(root, "HEAD", &allowed).is_err());
    write(&recipe, format!("{new}env: {{}}\n"));
    let recipe_change = commit(root);
    assert!(verify_build(root, &allowed, &recipe_change).is_err());
    let mut before = recipe_change;
    for file in [
        "ui/app.js",
        "Cargo.lock",
        "support/catalog.json",
        "src/main.rs",
    ] {
        write(&root.join(file), "changed");
        let after = commit(root);
        assert!(verify_build(root, &before, &after).is_err());
        before = after;
    }
    // A rename to an allowed path must still expose the deleted build input.
    fs::rename(root.join("src/main.rs"), root.join("docs/moved.rs")).unwrap();
    let renamed = commit(root);
    assert!(verify_build(root, &before, &renamed).is_err());
}
