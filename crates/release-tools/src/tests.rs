//! Strict, offline GitHub transcripts. Any additional request, asset upload,
//! or write in a failure path immediately fails the test.
use super::*;
use github::{Github, Request};
use serde_json::{Value, json};
use std::{collections::VecDeque, fs};

mod drafts;
mod links;
mod packages;

const TAG: &str = "v1.2.3";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOTES: &str = "## 변경 사항\n\n테스트 릴리스";
const INDEX: &str = "releases?per_page=100";
const RELEASE: &str = "releases/tags/v1.2.3";

fn write(path: &Path, data: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn directory() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(&root.join("Cargo.toml"), "[package]\nversion = \"1.2.3\"\n");
    write(
        &root.join("support/Info.plist"),
        r#"<?xml version="1.0"?><plist version="1.0"><dict>
        <key>CFBundleShortVersionString</key><string>1.2.3</string></dict></plist>"#,
    );
    write(&root.join(".github/release-notes/v1.2.3.md"), NOTES);
    write(
        &root.join(".github/packaging/release.md"),
        include_str!("../../../.github/packaging/release.md"),
    );
    for name in BINARIES {
        write(&root.join("packages").join(name), name);
        write(
            &root.join(format!("packages/{name}.sha256")),
            format!("{}  {name}\n", digest(name.as_bytes())),
        );
    }
    tmp
}

fn sums() -> String {
    BINARIES
        .iter()
        .map(|name| format!("{}  {name}\n", digest(name.as_bytes())))
        .collect()
}

fn assets() -> Value {
    let files: Vec<_> = asset_names().enumerate().map(|(i,name)| {
        let data = if name == SUMS {sums()} else {name.to_owned()};
        json!({
            "id":i+1, "name":name, "size":data.len(), "digest":format!("sha256:{}",digest(data.as_bytes())),
            "state":"uploaded","browser_download_url":format!("{BASE}/releases/download/{TAG}/{name}")
        })
    }).collect();
    Value::Array(files)
}

fn published(body: &str) -> Value {
    json!({
        "id":7,"tag_name":TAG,"draft":false,"prerelease":false,
        "assets":assets(),"html_url":format!("{BASE}/releases/tag/{TAG}"),"body":body
    })
}

fn versioned(body: &str) -> String {
    let mut result = body.replace(&format!("/blob/{TAG}/"), &format!("/blob/{SHA}/"));
    for asset in assets().as_array().unwrap() {
        let url = asset["browser_download_url"].as_str().unwrap();
        let hash = &asset["digest"].as_str().unwrap()[7..19];
        result = result.replace(url, &format!("{url}?v={hash}"));
    }
    result
}

enum Step {
    Api(String, Request, Vec<u8>),
    Upload,
}

#[derive(Default)]
struct Mock(VecDeque<Step>);

impl Mock {
    fn expect(&mut self, path: &str, request: Request, response: Value) {
        self.0.push_back(Step::Api(
            path.to_owned(),
            request,
            serde_json::to_vec(&response).unwrap(),
        ));
    }

    fn get(&mut self, path: &str, response: Value) {
        self.expect(path, Request::Get, response);
    }

    fn manifest(&mut self, raw: &str) {
        self.0.push_back(Step::Api(
            "releases/assets/5".into(),
            Request::Binary,
            raw.as_bytes().to_vec(),
        ));
    }

    fn source(&mut self) {
        self.get("commits/heads/main", json!({"sha":SHA}));
        self.get(&format!("commits/tags/{TAG}"), json!({"sha":SHA}));
    }

    fn sync(&mut self, release: Value) {
        self.get(&format!("commits/{SHA}"), json!({"sha":SHA}));
        self.get(RELEASE, release);
    }

    fn done(self) {
        assert!(self.0.is_empty(), "unused GitHub responses");
    }
}

impl Github for Mock {
    fn api(&mut self, path: &str, request: Request) -> Result<Vec<u8>> {
        let Some(Step::Api(expected, operation, response)) = self.0.pop_front() else {
            panic!("Unexpected GitHub request {path} {request:?}")
        };
        assert_eq!(path, expected);
        assert_eq!(request, operation);
        Ok(response)
    }

    fn upload(&mut self, directory: &Path, tag: &str) -> Result<()> {
        assert!(matches!(self.0.pop_front(), Some(Step::Upload)));
        assert_eq!(tag, TAG);
        for name in asset_names() {
            assert!(directory.join(name).is_file());
        }
        Ok(())
    }
}

#[test]
fn explicit_apply_and_source_arguments_only() {
    assert_eq!(sync_options(&[]).unwrap(), ("", false));
    let options = ["--source".into(), SHA.into(), "--apply".into()];
    assert_eq!(sync_options(&options).unwrap(), (SHA, true));
    assert_eq!(
        sync_options(&[format!("--source={SHA}")]).unwrap(),
        (SHA, false)
    );
    assert!(sync_options(&["--source".into()]).is_err());
    assert!(sync_options(&["--apply".into(), "--apply".into()]).is_err());
    assert!(sync_options(&["--clobber".into()]).is_err());
    assert!(run(&["publish".into(), TAG.into(), "--force".into()]).is_err());
}
