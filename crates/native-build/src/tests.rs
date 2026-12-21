use super::*;
use tempfile::{TempDir, tempdir};

fn fixture(parent: &Path, text: &str) -> TempDir {
    let stage = tempfile::tempdir_in(parent).unwrap();
    let next = stage.path().join("resources");
    fs::create_dir_all(next.join("runtime")).unwrap();
    fs::write(next.join(SERVER), text).unwrap();
    fs::write(next.join("runtime/ct_whisper"), text).unwrap();
    fs::write(next.join("LICENSE"), text).unwrap();
    stage
}

#[test]
fn fresh_and_rebuilt_outputs_contain_only_this_build() -> Result<()> {
    let dir = tempdir()?;
    let output = dir.path().join("검사 폴더");
    for text in ["one", "two"] {
        stage::publish(fixture(dir.path(), text), &output)?;
        assert_eq!(fs::read_to_string(output.join(SERVER))?, text);
        assert_eq!(fs::read_to_string(output.join("runtime/ct_whisper"))?, text);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    }
    Ok(())
}

#[test]
fn unrelated_files_and_directories_survive_rejected_replacements() -> Result<()> {
    let dir = tempdir()?;
    for file in ["personal.txt", "runtime/other.txt", "LICENSE"] {
        let parent = tempfile::tempdir_in(dir.path())?;
        let output = parent.path().join("out");
        if file == "LICENSE" {
            fs::create_dir(&output)?;
        } else {
            stage::publish(fixture(parent.path(), "old"), &output)?;
        }
        fs::write(output.join(file), "keep")?;
        assert!(stage::publish(fixture(parent.path(), "new"), &output).is_err());
        assert_eq!(fs::read(output.join(file))?, b"keep");
        if file != "LICENSE" {
            assert_eq!(fs::read(output.join(SERVER))?, b"old");
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn never_copy_or_replace_symlink_targets() -> Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempdir()?;
    let output = dir.path().join("out");
    let external = dir.path().join("other");
    let link = dir.path().join("link");
    fs::write(&external, "keep")?;
    symlink(&external, &link)?;
    assert!(stage::copy(&link, dir.path().join("copy")).is_err());
    fs::create_dir_all(output.join("runtime"))?;
    symlink(&external, output.join(SERVER))?;
    assert!(stage::publish(fixture(dir.path(), "new"), &output).is_err());
    assert!(output.join(SERVER).is_symlink());
    let alias = dir.path().join("alias");
    symlink(&output, &alias)?;
    assert!(stage::publish(fixture(dir.path(), "new"), &alias).is_err());
    assert!(alias.is_symlink());
    assert_eq!(fs::read(external)?, b"keep");
    Ok(())
}

#[test]
fn checkout_must_match_exact_commit_root_and_contents() -> Result<()> {
    let dir = tempdir()?;
    let source = dir.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(source)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", source.join("no-user-config"))
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=no-hooks",
                "-c",
                "init.templateDir=",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::create_dir(source.join("lib"))?;
    let file = source.join("lib/source");
    fs::write(&file, "fixture")?;
    git(&["add", "lib/source"]);
    git(&["commit", "-qm", "fixture"]);
    let revision = git(&["rev-parse", "HEAD"]);
    validate_checkout(source, &revision)?;
    assert!(validate_checkout(source, REV).is_err());
    assert!(validate_checkout(&source.join("lib"), &revision).is_err());
    fs::write(source.join("untracked"), "untracked")?;
    assert!(validate_checkout(source, &revision).is_err());
    fs::remove_file(source.join("untracked"))?;
    fs::write(file, "modified")?;
    assert!(validate_checkout(source, &revision).is_err());
    git(&["add", "lib/source"]);
    assert!(validate_checkout(source, &revision).is_err());
    Ok(())
}

#[test]
fn invalid_flags_fail_before_build_or_download() {
    for args in [
        vec![],
        vec!["unknown", "--output", "here"],
        vec!["resources", "--output"],
        vec!["resources", "--output", "--llama"],
        vec!["resources", "--output", ""],
        vec!["resources", "--output", "one", "--output", "two"],
        vec!["resources", "--llama", "one", "--llama", "two"],
        vec!["verify-portable", "--llama", "source", "--output", "dir"],
        vec!["portable", "--llama"],
        vec!["resources", "--unsafe", "path"],
    ] {
        assert!(dispatch(args.into_iter().map(OsString::from)).is_err());
    }
}
