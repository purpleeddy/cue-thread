//! Use the real catalog's profile graph with tiny pinned payloads. The fixture
//! has no HTTP client, and every path (including legacy storage) is isolated.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::Cursor,
};
use transfer::Response;

mod catalogs;
mod components;
mod legacy;
mod recovery;
mod removals;
mod transfers;

#[test]
fn verification_includes_partial_blocks_and_rejects_same_size_changes() {
    let root = tempfile::tempdir().unwrap();
    let mut bytes = vec![0x51; CHUNK + 1];
    let file = catalog::Entry {
        path: "weights.bin".into(),
        size: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        url: String::new(),
    };
    let path = root.path().join(&file.path);
    write(&path, &bytes);
    assert_eq!(files::verify_file(&path, &file).unwrap().size, file.size);
    bytes[CHUNK] ^= 1;
    write(&path, &bytes);
    assert!(matches!(files::verify_file(&path, &file), Err(Error::Hash)));
    write(&path, &bytes[..CHUNK]);
    assert!(matches!(files::verify_file(&path, &file), Err(Error::Size)));
}

fn base() -> Value {
    serde_json::from_str(include_str!("../../../support/catalog.json")).unwrap()
}

fn portable() -> Value {
    let mut base = base();
    let mut cpu: Value =
        serde_json::from_str(include_str!("../../../support/portable_catalog.json")).unwrap();
    assert!(cpu.get("profiles").is_none());
    let excluded = cpu["exclude_recognizers"].as_array().unwrap();
    let replacements = cpu["recognizers"].as_object().unwrap();
    let profiles = base["profiles"].as_array_mut().unwrap();
    profiles.retain(|p| !excluded.contains(&p["qwen"]));
    for p in profiles {
        if let Some(replacement) = replacements.get(p["qwen"].as_str().unwrap()) {
            p["qwen"] = replacement["qwen"].clone();
            p["asr"] = replacement["asr"].clone();
        }
    }
    let parts = base["components"].as_object_mut().unwrap();
    assert!(
        cpu["components"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| !parts.contains_key(k))
    );
    parts.retain(|k, _| !excluded.contains(&json!(k)) && !replacements.contains_key(k));
    parts.append(cpu["components"].as_object_mut().unwrap());
    base
}

fn entry(key: &str) -> Value {
    json!({
        "path":format!("{key}.bin"),
        "size":key.len(),
        "sha256":format!("{:x}", Sha256::digest(key)),
        "url":format!("https://example.invalid/{key}.bin")
    })
}

fn write(path: &Path, data: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn profile<'a>(scan: &'a Value, id: &str) -> &'a Value {
    if id == "speaker" {
        &scan["speaker"]
    } else {
        scan["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    data: Value,
    calls: RefCell<Vec<(String, u64)>>,
    replies: RefCell<BTreeMap<String, Response>>,
    events: RefCell<Vec<Value>>,
    free: Cell<u64>,
}

impl Downloader for Fixture {
    fn request(&self, url: &str, offset: u64) -> Result<Response> {
        let key = url
            .strip_prefix("https://example.invalid/")
            .unwrap()
            .strip_suffix(".bin")
            .unwrap();
        self.calls.borrow_mut().push((key.into(), offset));
        if let Some(reply) = self.replies.borrow_mut().remove(key) {
            return Ok(reply);
        }
        let size = key.len();
        Ok(Response {
            status: if offset > 0 { 206 } else { 200 },
            range: (offset > 0).then(|| format!("bytes {offset}-{}/{size}", size - 1)),
            body: Box::new(Cursor::new(key.as_bytes()[offset as usize..].to_vec())),
        })
    }
}

impl Fixture {
    fn new() -> Self {
        Self::with_catalog(base())
    }

    fn with_catalog(mut data: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("한글 모델 🦜");
        for (key, part) in data["components"].as_object_mut().unwrap() {
            part["files"] = json!([entry(key)]);
        }
        Self {
            dir,
            root,
            data,
            calls: RefCell::default(),
            replies: RefCell::default(),
            events: RefCell::default(),
            free: Cell::new(2 * 1024 * 1024 * 1024),
        }
    }

    fn request<'a>(&self, action: &'a str, id: &'a str) -> Request<'a> {
        Request {
            action,
            id,
            token: None,
            protected: &[],
        }
    }

    fn execute(
        &self,
        root: &Path,
        request: Request<'_>,
        progress: impl Fn(Value) -> io::Result<()>,
    ) -> Result<Value> {
        let context = Context {
            speaker_home: None,
            downloader: Some(self),
            free: &|_| Ok(self.free.get()),
            progress: &progress,
        };
        context.execute(root, &self.data, request)
    }

    fn run(&self, action: &str, id: &str) -> Result<Value> {
        self.execute(&self.root, self.request(action, id), |event| {
            self.events.borrow_mut().push(event);
            Ok(())
        })
    }

    fn reply(&self, key: &str, body: &[u8], range: Option<&str>) {
        self.replies.borrow_mut().insert(
            key.to_owned(),
            Response {
                status: if range.is_some() { 206 } else { 200 },
                range: range.map(str::to_owned),
                body: Box::new(Cursor::new(body.to_owned())),
            },
        );
    }

    fn install(&self, id: &str) -> Value {
        self.run("install", id).unwrap()
    }

    fn scan(&self) -> Value {
        self.run("scan", "").unwrap()
    }

    fn status(&self, id: &str) -> Value {
        profile(&self.scan(), id).clone()
    }

    fn confirmed(&self, action: &str, id: &str, token: &str, protected: &[&str]) -> Result<Value> {
        let request = Request {
            action,
            id,
            token: Some(token),
            protected,
        };
        self.execute(&self.root, request, |_| Ok(()))
    }

    fn remove(&self, action: &str, id: &str, protected: &[&str]) -> Result<Value> {
        let status = self.status(id);
        self.confirmed(
            action,
            id,
            status["removal_token"].as_str().unwrap(),
            protected,
        )
    }

    fn state(&self) -> Value {
        files::read_json(&self.root.join("selection.json"), 32_000)
            .unwrap()
            .unwrap_or(json!({}))
    }

    fn select(&self, data: Value) {
        write(&self.root.join("selection.json"), data.to_string());
    }

    fn file(&self, key: &str) -> PathBuf {
        self.root.join(format!("components/{key}/{key}.bin"))
    }

    fn partial(&self, key: &str) -> PathBuf {
        self.root.join(format!("partial/{key}/{key}.bin"))
    }
}
