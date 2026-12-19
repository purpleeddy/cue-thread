//! Release links are derived from the uploaded files only after checking the
//! complete manifest against GitHub's independent size and digest metadata.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use similar::TextDiff;

use super::{
    BASE, BINARIES, SUMS, asset_names, digest,
    github::{Github, Request},
    lower_hex, valid_tag,
};

pub(crate) type Digests = BTreeMap<&'static str, String>;

fn verified_digests(gh: &mut dyn Github, release: &Value, tag: &str) -> Result<Digests> {
    ensure!(
        release["tag_name"] == tag
            && release["html_url"] == format!("{BASE}/releases/tag/{tag}")
            && release["draft"] == false
            && release["prerelease"] == false,
        "Expected a published stable release for the requested tag"
    );
    let assets = release["assets"]
        .as_array()
        .context("Missing release assets")?;
    ensure!(
        assets.len() == BINARIES.len() + 1,
        "Expected exactly four packages and {SUMS}"
    );
    let mut digests = Digests::new();
    for name in asset_names() {
        let item = assets
            .iter()
            .find(|a| a["name"] == name)
            .with_context(|| format!("Missing release asset {name}"))?;
        let hash = item["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .unwrap_or_default();
        ensure!(
            item["state"] == "uploaded"
                && item["size"].as_u64().is_some_and(|s| s > 0)
                && item["browser_download_url"] == format!("{BASE}/releases/download/{tag}/{name}")
                && lower_hex(hash, 64),
            "Invalid release metadata for {name}"
        );
        digests.insert(name, hash.to_owned());
    }
    let manifest = assets
        .iter()
        .find(|item| item["name"] == SUMS)
        .context("Missing manifest")?;
    let id = manifest["id"]
        .as_u64()
        .context("Invalid manifest asset ID")?;
    let raw = gh.api(&format!("releases/assets/{id}"), Request::Binary)?;
    ensure!(
        manifest["size"] == raw.len() && digest(&raw) == digests[SUMS],
        "{SUMS} does not match GitHub's digest or size"
    );
    let mut lines: Vec<_> = std::str::from_utf8(&raw)?.lines().collect();
    let mut expected = BINARIES.map(|name| format!("{}  {name}", digests[name]));
    lines.sort_unstable();
    expected.sort_unstable();
    ensure!(
        raw.is_ascii() && lines == expected,
        "{SUMS} does not match the four package digests"
    );
    Ok(digests)
}

// Match complete Markdown destinations only. Preserve every other byte,
// including the existing body's line endings, and reject ambiguous edits.
fn replace_link(body: &mut String, pattern: &str, url: &str) -> Result<()> {
    let re = Regex::new(&format!(r"\]\(({pattern})\)"))?;
    let mut matches = re.captures_iter(body);
    let first = matches.next().and_then(|m| m.get(1)).map(|m| m.range());
    ensure!(
        first.is_some() && matches.next().is_none(),
        "Expected exactly one Markdown link for {url}"
    );
    body.replace_range(first.context("Missing release link")?, url);
    Ok(())
}

pub(crate) fn update_body(
    original: &str,
    hashes: &Digests,
    tag: &str,
    source: &str,
) -> Result<String> {
    let mut body = original.to_owned();
    for name in asset_names() {
        let path = format!("{BASE}/releases/download/{tag}/{name}");
        let digest = hashes.get(name).context("Missing package digest")?;
        ensure!(lower_hex(digest, 64), "Invalid package digest");
        let pattern = format!(r"{}(?:\?v=[a-f0-9]{{12}})?", regex::escape(&path));
        replace_link(&mut body, &pattern, &format!("{path}?v={}", &digest[..12]))?;
    }
    for doc in ["guide.md", "platform.md"] {
        let pattern = format!(
            r"{}/blob/(?:{}|[a-f0-9]{{40}})/docs/{}",
            regex::escape(BASE),
            regex::escape(tag),
            regex::escape(doc)
        );
        replace_link(
            &mut body,
            &pattern,
            &format!("{BASE}/blob/{source}/docs/{doc}"),
        )?;
    }
    Ok(body)
}

pub(crate) fn resolve_build(
    gh: &mut dyn Github,
    tag: &str,
    source: &str,
) -> Result<(String, String)> {
    let tag = if tag == "latest" {
        gh.get("releases/latest")?["tag_name"]
            .as_str()
            .context("Missing latest tag")?
            .to_owned()
    } else {
        tag.to_owned()
    };
    ensure!(valid_tag(&tag), "Unexpected release tag");
    if !source.is_empty() {
        return Ok((tag, source.to_owned()));
    }
    // Re-checking a replaced build must not silently reset a pinned commit.
    let release = gh.get(&format!("releases/tags/{tag}"))?;
    let body = release["body"].as_str().context("Missing release body")?;
    let re = Regex::new(&format!(
        r"{}/blob/([a-f0-9]{{40}})/docs/(?:guide|platform)\.md",
        regex::escape(BASE)
    ))?;
    let pinned: BTreeSet<_> = re.captures_iter(body).map(|m| m[1].to_owned()).collect();
    ensure!(
        pinned.len() <= 1,
        "Conflicting build commits in release notes"
    );
    let sha = if let Some(sha) = pinned.into_iter().next() {
        sha
    } else {
        gh.get(&format!("commits/{tag}"))?["sha"]
            .as_str()
            .context("Missing tag commit")?
            .to_owned()
    };
    Ok((tag, sha))
}

pub(crate) fn sync(gh: &mut dyn Github, tag: &str, source: &str, apply: bool) -> Result<()> {
    ensure!(
        valid_tag(tag) && lower_hex(source, 40),
        "Expected a vX.Y.Z tag and a full lowercase source commit SHA"
    );
    ensure!(
        gh.get(&format!("commits/{source}"))?["sha"] == source,
        "Unexpected source commit"
    );
    let path = format!("releases/tags/{tag}");
    let release = gh.get(&path)?;
    let hashes = verified_digests(gh, &release, tag)?;
    let old = release["body"].as_str().context("Missing release body")?;
    let new = update_body(old, &hashes, tag, source)?;
    if old == new {
        println!("Release links are up to date.");
        return Ok(());
    }
    let diff = TextDiff::from_lines(old, &new);
    print!(
        "{}",
        diff.unified_diff()
            .header(tag, "proposed")
            .missing_newline_hint(false)
    );
    if apply {
        let id = release["id"].as_u64().context("Missing release ID")?;
        let current = gh.get(&path)?;
        ensure!(
            ["id", "body", "tag_name", "draft", "prerelease"]
                .iter()
                .all(|k| current[k] == release[k])
                && verified_digests(gh, &current, tag)? == hashes,
            "Release changed during verification. Run again."
        );
        let result = gh.json(
            &format!("releases/{id}"),
            Request::Patch(json!({"body":new})),
        )?;
        ensure!(
            result["body"] == new,
            "GitHub returned a different release body"
        );
    }
    Ok(())
}
