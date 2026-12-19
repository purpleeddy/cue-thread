//! The only GitHub boundary. Use argument vectors throughout, and send bodies
//! over stdin so release notes never become command-line or shell input.
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{REPO, asset_names};

#[derive(Debug, PartialEq)]
pub(crate) enum Request {
    Get,
    Pages,
    Binary,
    Post(Value),
    Patch(Value),
}

pub(crate) trait Github {
    fn api(&mut self, path: &str, request: Request) -> Result<Vec<u8>>;
    fn upload(&mut self, directory: &Path, tag: &str) -> Result<()>;

    fn json(&mut self, path: &str, request: Request) -> Result<Value> {
        let bytes = self.api(path, request)?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("Invalid GitHub response for {path}"))
    }

    fn get(&mut self, path: &str) -> Result<Value> {
        self.json(path, Request::Get)
    }
}

pub(crate) struct Gh;

fn upload_command(directory: &Path, tag: &str) -> Command {
    let mut cmd = Command::new("gh");
    cmd.env("GH_HOST", "github.com")
        .args(["release", "upload", tag, "--repo", REPO])
        .args(asset_names().map(|name| directory.join(name)));
    cmd
}

impl Github for Gh {
    fn api(&mut self, path: &str, request: Request) -> Result<Vec<u8>> {
        let mut command = Command::new("gh");
        command
            .args(["api", "--hostname", "github.com"])
            .arg(format!("repos/{REPO}/{path}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let body = match request {
            Request::Get => None,
            Request::Pages => {
                command.args(["--paginate", "--slurp"]);
                None
            }
            Request::Binary => {
                command.args(["-H", "Accept: application/octet-stream"]);
                None
            }
            Request::Post(ref body) | Request::Patch(ref body) => {
                let verb = if matches!(request, Request::Post(_)) {
                    "POST"
                } else {
                    "PATCH"
                };
                command
                    .args(["-X", verb, "--input", "-"])
                    .stdin(Stdio::piped());
                Some(serde_json::to_vec(body)?)
            }
        };
        let mut child = command.spawn().context("Cannot start gh api")?;
        let written = if let Some(body) = body {
            child
                .stdin
                .take()
                .context("Missing gh input pipe")?
                .write_all(&body)
        } else {
            Ok(())
        };
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), "GitHub API call failed for {path}");
        written?;
        Ok(output.stdout)
    }

    fn upload(&mut self, directory: &Path, tag: &str) -> Result<()> {
        let status = upload_command(directory, tag)
            .stdin(Stdio::null())
            .status()?;
        ensure!(status.success(), "Release upload failed");
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn upload_uses_exact_asset_list_without_overwriting_existing_files() {
    let command = upload_command(Path::new("packages"), "v1.2.3");
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(args[..5], ["release", "upload", "v1.2.3", "--repo", REPO]);
    let paths: Vec<_> = asset_names()
        .map(|s| Path::new("packages").join(s))
        .collect();
    assert_eq!(args[5..], paths);
}
