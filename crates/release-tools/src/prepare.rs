//! Publication gates bind a release to main, its tag, the app versions, and
//! the exact packages from the selected build. Never replace a modified draft.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use regex::bytes::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    BASE, BINARIES, REPO, SUMS, asset_names, digest,
    github::{Github, Request},
    links::{self, Digests},
    lower_hex, valid_tag,
};

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git").current_dir(root).args(args).output()?;
    ensure!(output.status.success(), "git {} failed", args[0]);
    Ok(output.stdout)
}

fn recipe(root: &Path, sha: &str) -> Result<Vec<u8>> {
    let bytes = git(
        root,
        &["show", &format!("{sha}:.github/workflows/build.yml")],
    )?;
    // Only the push trigger's list may differ, not the packaging recipe.
    let filter = Regex::new(r"(?m)^    paths-ignore:\n(?:      - [^\n]+\n)+")?;
    Ok(filter.replace(&bytes, &b""[..]).into_owned())
}

pub(crate) fn verify_build(root: &Path, source: &str, target: &str) -> Result<()> {
    ensure!(
        lower_hex(source, 40) && lower_hex(target, 40),
        "Invalid build or release commit"
    );
    git(root, &["merge-base", "--is-ancestor", source, target])?;
    let changes = git(
        root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            source,
            target,
            "--",
        ],
    )?;
    for path in std::str::from_utf8(&changes)?
        .split('\0')
        .filter(|p| !p.is_empty())
    {
        if path.starts_with("docs/")
            || path.starts_with(".github/release-notes/")
            || path.starts_with("crates/release-tools/")
            || matches!(
                path,
                "README.md"
                    | ".gitignore"
                    | ".github/packaging/release.md"
                    | ".github/workflows/sign.yml"
                    | "support/notarize-dmg.sh"
            )
        {
            continue;
        }
        if path == ".github/workflows/build.yml" && recipe(root, source)? == recipe(root, target)? {
            continue;
        }
        bail!("Build input changed: {path}. Run Desktop builds on main.");
    }
    Ok(())
}

/// Only the owner-created tag workflow may request automatic signing. Its
/// run-name is the tag, which check_source also resolves against main.
pub(crate) fn verify_tag_run(event: &Value, tag: &str, sha: &str) -> Result<()> {
    let (owner, _) = REPO.split_once('/').context("Invalid repository")?;
    let workflow = &event["workflow"];
    let run = &event["workflow_run"];
    // GitHub may put the evaluated run-name (the tag) in workflow_run.name.
    // Bind the run to the workflow definition independently of that label.
    ensure!(
        workflow["name"] == "Release tag"
            && workflow["path"] == ".github/workflows/tag.yml"
            && workflow["id"]
                .as_u64()
                .is_some_and(|id| id > 0 && run["workflow_id"] == id),
        "Release tag workflow identity mismatch"
    );
    ensure!(
        valid_tag(tag)
            && lower_hex(sha, 40)
            && event["action"] == "completed"
            && event["repository"]["full_name"] == REPO
            && (run["name"] == workflow["name"] || run["name"] == tag)
            && run["path"] == ".github/workflows/tag.yml"
            && run["event"] == "push"
            && run["status"] == "completed"
            && run["conclusion"] == "success"
            && run["head_repository"]["full_name"] == REPO
            && run["head_sha"] == sha
            && run["display_title"] == tag
            && run["actor"]["login"] == owner
            && run["triggering_actor"]["login"] == owner,
        "Expected a successful owner-triggered Release tag run for this repository, tag and commit"
    );
    Ok(())
}

pub(crate) fn check_source(root: &Path, gh: &mut dyn Github, tag: &str, sha: &str) -> Result<()> {
    ensure!(
        valid_tag(tag) && lower_hex(sha, 40),
        "Invalid release tag or commit"
    );
    let cargo: toml::Table = fs::read_to_string(root.join("Cargo.toml"))?.parse()?;
    let version = cargo
        .get("package")
        .and_then(|p| p.get("version"))
        .and_then(toml::Value::as_str)
        .context("Missing Cargo package version")?;
    let mac = plist::Value::from_file(root.join("support/Info.plist"))?;
    let mac_version = mac
        .as_dictionary()
        .and_then(|p| p.get("CFBundleShortVersionString"))
        .and_then(plist::Value::as_string);
    ensure!(
        tag == format!("v{version}") && mac_version == Some(version),
        "Tag, Cargo and app versions must match"
    );
    for reference in ["heads/main", &format!("tags/{tag}")] {
        ensure!(
            gh.get(&format!("commits/{reference}"))?["sha"] == sha,
            "Release requires the current main commit and its matching tag"
        );
    }
    Ok(())
}

pub(crate) fn release_body(root: &Path, tag: &str, revision: &str) -> Result<String> {
    ensure!(
        valid_tag(tag) && (revision == tag || lower_hex(revision, 40)),
        "Invalid release tag or commit"
    );
    let path = root.join(".github/release-notes").join(format!("{tag}.md"));
    let notes =
        fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?;
    let notes = notes.trim();
    ensure!(
        !notes.is_empty() && !notes.lines().any(|line| line.trim() == "## 다운로드"),
        "Expected version changes without a download section in {}",
        path.display()
    );
    let template = fs::read_to_string(root.join(".github/packaging/release.md"))?;
    ensure!(
        template.matches("{notes}").count() == 1,
        "Missing or duplicate release notes placeholder"
    );
    Ok(template
        .replace("{assets}", &format!("{BASE}/releases/download/{tag}"))
        .replace("{docs}", &format!("{BASE}/blob/{revision}/docs"))
        .replace("{notes}", notes)
        .replace("\r\n", "\n"))
}

pub(crate) fn pending_draft(root: &Path, gh: &mut dyn Github, tag: &str) -> Result<Option<Value>> {
    ensure!(valid_tag(tag), "Invalid release tag");
    let pages = gh.json("releases?per_page=100", Request::Pages)?;
    let mut existing = None;
    for page in pages
        .as_array()
        .context("Expected a paginated release response")?
    {
        for item in page.as_array().context("Invalid release page")? {
            if item["tag_name"].as_str().context("Missing release tag")? != tag {
                continue;
            }
            ensure!(
                existing.is_none()
                    && item["draft"] == true
                    && item["prerelease"] == false
                    && item["assets"] == json!([])
                    && item["name"] == format!("CueThread {}", &tag[1..])
                    && item["target_commitish"] == "main"
                    && item["body"] == release_body(root, tag, tag)?,
                "Existing release or modified draft requires manual review"
            );
            existing = Some(item.clone());
        }
    }
    Ok(existing)
}

fn file_hash(path: &Path) -> Result<String> {
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file() && info.len() > 0,
        "Invalid package: {}",
        path.display()
    );
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn prepare(root: &Path, tag: &str, sha: &str) -> Result<(String, Digests)> {
    let body = release_body(root, tag, sha)?;
    let directory = root.join("packages");
    ensure!(
        directory.symlink_metadata()?.is_dir(),
        "Invalid packages directory"
    );
    let mut digests = Digests::new();
    let mut manifest = String::new();
    for name in BINARIES {
        let hash = file_hash(&directory.join(name))?;
        let checksum = directory.join(format!("{name}.sha256"));
        let line = format!("{hash}  {name}");
        ensure!(
            checksum.symlink_metadata()?.is_file() && fs::read_to_string(checksum)?.trim() == line,
            "Checksum mismatch: {name}"
        );
        manifest.push_str(&line);
        manifest.push('\n');
        digests.insert(name, hash);
    }
    digests.insert(SUMS, digest(manifest.as_bytes()));
    let body = links::update_body(&body, &digests, tag, sha)?;
    let mut output = File::create_new(directory.join(SUMS))?;
    output.write_all(manifest.as_bytes())?;
    output.sync_all()?;
    Ok((body, digests))
}

fn endpoint(draft: &Value) -> Result<String> {
    let id = draft["id"].as_u64().context("Invalid draft ID")?;
    Ok(format!("releases/{id}"))
}

pub(crate) fn publish(root: &Path, gh: &mut dyn Github, tag: &str, sha: &str) -> Result<()> {
    let existing = pending_draft(root, gh, tag)?;
    let (body, digests) = prepare(root, tag, sha)?;
    let name = format!("CueThread {}", &tag[1..]);
    let (path, expected_body, target) = if let Some(existing) = &existing {
        let path = endpoint(existing)?;
        let draft = gh.get(&path)?;
        ensure!(
            [
                "id",
                "draft",
                "prerelease",
                "assets",
                "name",
                "tag_name",
                "target_commitish",
                "body"
            ]
            .iter()
            .all(|key| draft[key] == existing[key]),
            "Release draft changed before upload"
        );
        (
            path,
            existing["body"].as_str().context("Missing draft body")?,
            "main".to_owned(),
        )
    } else {
        let draft = gh.json(
            "releases",
            Request::Post(json!({
                "tag_name":tag,"target_commitish":sha,"name":name,"body":body,"draft":true
            })),
        )?;
        // For an existing tag GitHub can return its default branch even
        // though we requested the checked commit. Pin the actual draft
        // target so a change during upload always requires review.
        let target = draft["target_commitish"]
            .as_str()
            .context("Missing draft target")?;
        ensure!(
            (target == sha || target == "main")
                && draft["draft"] == true
                && draft["prerelease"] == false
                && draft["tag_name"] == tag
                && draft["name"] == name
                && draft["body"] == body
                && draft["assets"] == json!([]),
            "Unexpected draft before upload"
        );
        (endpoint(&draft)?, body.as_str(), target.to_owned())
    };
    gh.upload(&root.join("packages"), tag)?;
    let current = gh.get(&path)?;
    let assets = current["assets"]
        .as_array()
        .context("Missing uploaded assets")?;
    ensure!(
        endpoint(&current)? == path
            && current["draft"] == true
            && current["tag_name"] == tag
            && current["target_commitish"] == target
            && current["body"] == expected_body
            && current["prerelease"] == false
            && current["name"] == name
            && assets.len() == digests.len()
            && asset_names().all(|file| {
                assets.iter().any(|a| {
                    a["state"] == "uploaded"
                        && a["name"] == file
                        && a["digest"] == format!("sha256:{}", digests[file])
                })
            }),
        "Draft or uploaded package digests changed"
    );
    // Close the race between the initial source check and large uploads.
    check_source(root, gh, tag, sha)?;
    gh.api(
        &path,
        Request::Patch(json!({"draft":false,"body":body,"target_commitish":sha})),
    )?;
    links::sync(gh, tag, sha, false)
}
