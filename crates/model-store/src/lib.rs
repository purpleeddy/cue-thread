//! Offline inventory and explicit, verified model installation for CueThread.
//!
//! Only the three transfer actions have a network client. Scans do not create
//! directories, acquire a file lock, or read the contents of model files.
mod catalog;
mod files;
mod install;
mod inventory;
mod partials;
mod removal;
mod tokens;
mod transfer;

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use catalog::{Catalog, Profile};
use inventory::View;
use serde_json::{Value, json};
use transfer::{Downloader, Https};

const CHUNK: usize = 1024 * 1024;
const RESERVE: u64 = 64 * CHUNK as u64;
const STAGE_RESERVE: u64 = 512 * CHUNK as u64;
const INVALID: &str = "모델 버전을 확인할 수 없습니다. 앱을 업데이트하거나 다른 모델을 선택하세요.";
const BAD_SELECTION: &str = "모델 선택 정보를 확인할 수 없습니다.";
const STALE: &str = "모델 목록이 변경되었습니다. 삭제할 파일을 다시 확인하세요.";
const CHANGED: &str = "모델 파일이 변경되었습니다. 다시 확인하세요.";
const PRE_RECEIPT: [&str; 2] = ["advanced", "maximum"];

type Result<T> = std::result::Result<T, Error>;

/// Only these messages cross the worker boundary. In particular, do not
/// forward filesystem paths, signed download URLs or response bodies.
#[derive(Debug)]
enum Error {
    Message(String),
    Size,
    Hash,
}

impl Error {
    fn message(self) -> String {
        match self {
            Self::Message(text) => text,
            Self::Size => "모델 파일 크기가 다릅니다. 다시 설치하세요.".into(),
            Self::Hash => "모델 무결성 검사에 실패했습니다. 다시 설치하세요.".into(),
        }
    }
}

impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Message(message.to_owned())
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        use io::ErrorKind::*;
        match error.kind() {
            StorageFull | QuotaExceeded => {
                "저장 공간이 부족합니다. 여유 공간을 확보하고 다운로드를 이어받으세요."
            }
            PermissionDenied | ReadOnlyFilesystem => {
                "모델 폴더에 접근할 수 없습니다. 폴더의 읽기 및 쓰기 권한을 확인하세요."
            }
            _ => "모델 파일을 읽거나 저장하지 못했습니다. 저장 장치와 폴더 권한을 확인하세요.",
        }
        .into()
    }
}

fn check(condition: bool, message: &'static str) -> Result<()> {
    if !condition {
        return Err(message.into());
    }
    Ok(())
}

/// Use the same bounded, regular-file-only read for inventory and activation.
/// A read error must never activate a legacy installation by accident.
pub fn read_selection(root: &Path) -> std::result::Result<Value, String> {
    match files::read_json(&root.join("selection.json"), 32_000) {
        Ok(Some(state)) if state.is_object() => Ok(state),
        Ok(None) => Ok(json!({})),
        _ => Err("기존 모델 선택 정보를 읽을 수 없습니다. 모델 폴더를 확인하세요.".into()),
    }
}

/// All parameters except the root and the import source are catalog identifiers
/// or confirmation tokens. The caller supplies its compiled-in catalog.
pub struct Request<'a> {
    pub action: &'a str,
    pub id: &'a str,
    pub token: Option<&'a str>,
    pub protected: &'a [&'a str],
}

impl Request<'_> {
    pub fn transfers(&self) -> bool {
        matches!(self.action, "download" | "trial" | "install" | "stage")
    }
}

/// Execute a single worker transaction. A closed progress pipe interrupts work.
pub fn run(
    root: &Path,
    catalog: &Value,
    request: Request<'_>,
    progress: impl Fn(Value) -> io::Result<()>,
) -> std::result::Result<Value, String> {
    let speaker_home = std::env::var_os("CUETHREAD_SPEAKER_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let https = request.transfers().then(Https::new);
    let context = Context {
        speaker_home: speaker_home.as_deref(),
        downloader: https.as_ref().map(|client| client as &dyn Downloader),
        free: &files::available_space,
        progress: &progress,
    };
    context
        .execute(root, catalog, request)
        .map_err(|error| error.message())
}

struct Context<'a> {
    speaker_home: Option<&'a Path>,
    downloader: Option<&'a dyn Downloader>,
    free: &'a dyn Fn(&Path) -> io::Result<u64>,
    progress: &'a dyn Fn(Value) -> io::Result<()>,
}

impl Context<'_> {
    fn execute(&self, root: &Path, data: &Value, request: Request<'_>) -> Result<Value> {
        let catalog = Catalog::parse(data)?;
        let id = request.id;
        match request.action {
            "scan" => return Store::open(root, &catalog, self)?.scan(),
            "import" | "clear" | "clear_partials" => (),
            "install" | "stage" | "trial" | "download" | "remove" | "remove_current" | "cancel"
            | "verify" => {
                catalog.profile(id)?;
            }
            _ => return Err("지원하지 않는 모델 작업입니다.".into()),
        }
        files::check_root(root)?;
        files::mkdir(root)?;
        let _lock = files::lock(root)?;
        let store = Store::open(root, &catalog, self)?;
        match request.action {
            "import" => store.import(&Store::open(Path::new(id), &catalog, self)?)?,
            "clear" => store.clear(id)?,
            "clear_partials" => store.clear_partials(id)?,
            "remove" | "remove_current" => store.remove(
                catalog.profile(id)?,
                request.action == "remove_current",
                request.token.unwrap_or_default(),
                request.protected,
            )?,
            "verify" | "cancel" => {
                store.verify_or_cancel(catalog.profile(id)?, request.action == "cancel")?
            }
            _ => {
                if matches!(request.action, "download" | "trial") {
                    store.pin_selection(request.action == "trial")?;
                }
                store.install(catalog.profile(id)?, request.action == "stage")?;
            }
        }
        store.scan()
    }
}

struct Legacy {
    path: PathBuf,
    deletable: bool,
}

struct Store<'a> {
    root: &'a Path,
    catalog: &'a Catalog,
    legacy: BTreeMap<String, Legacy>,
    context: &'a Context<'a>,
}

impl<'a> Store<'a> {
    fn open(root: &'a Path, catalog: &'a Catalog, context: &'a Context<'a>) -> Result<Self> {
        files::check_root(root)?;
        let mut store = Self {
            root,
            catalog,
            context,
            legacy: BTreeMap::new(),
        };
        for base in ["components", "partial"] {
            let folder = root.join(base);
            if files::directory(&folder)? {
                for key in catalog.parts.keys() {
                    files::directory(&folder.join(key))?;
                }
            }
        }
        if !files::present(&root.join(".cuethread-store"))? {
            store.find_legacy(root, &[("qwen17", "qwen"), ("hy18q8", "hy")]);
            let default = root.parent().unwrap_or(root).join("SpeakerModels");
            store.find_legacy(
                context.speaker_home.unwrap_or(&default),
                &[("speaker", "model")],
            );
        }
        Ok(store)
    }

    fn scan(&self) -> Result<Value> {
        View::read(self)?.scan()
    }

    fn target(&self, key: &str) -> PathBuf {
        self.root.join("components").join(key)
    }

    fn backup(&self, key: &str) -> PathBuf {
        self.root
            .join("components")
            .join(format!(".{key}.previous"))
    }

    fn partial(&self, key: &str) -> PathBuf {
        self.root.join("partial").join(key)
    }

    fn marker(&self, key: &str, legacy: bool) -> PathBuf {
        let suffix = if legacy {
            ".legacy.invalid"
        } else {
            ".invalid"
        };
        self.root.join(format!("{key}{suffix}"))
    }

    fn receipt(&self, id: &str) -> PathBuf {
        self.root.join(format!(".{id}.installed"))
    }

    fn progress(
        &self,
        stage: &str,
        message: &str,
        received: u64,
        total: u64,
        speed: u64,
    ) -> Result<()> {
        (self.context.progress)(json!({
            "stage": stage, "message": message, "received": received, "total": total, "speed": speed,
            "eta": total.saturating_sub(received).checked_div(speed).unwrap_or(0)
        })).map_err(|_| "작업 중단".into())
    }

    fn verifying(&self, message: &str) -> Result<()> {
        self.progress("verifying", message, 0, 0, 0)
    }
}

#[cfg(test)]
mod tests;
