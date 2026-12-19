//! Personal, opt-in CLI experiment. The caller obtains scope-specific consent.
//! A CLI login status does not establish an account's usage limits.
//! Never pass credentials, recordings, or filenames to this adapter.

// Only providers with a dedicated, sandboxed adapter can be connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Codex,
    Claude,
    Antigravity,
}

impl Provider {
    pub(crate) const ALL: [Self; 3] = [Self::Codex, Self::Claude, Self::Antigravity];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.id() == name)
    }
}

// Each provider appears in at most one list. Absence from all three means
// no installation was found. Only provider IDs leave the scanner.
#[derive(Default)]
pub(crate) struct Inventory {
    pub installed: Vec<Provider>,
    pub invalid: Vec<Provider>,
    pub failed: Vec<Provider>,
    pub detected_clis: Vec<&'static str>,
}

#[cfg(target_os = "macos")]
impl Inventory {
    pub(crate) fn scan_failed() -> Self {
        Self {
            failed: Provider::ALL.to_vec(),
            ..Default::default()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ModelChoice {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub has_persistent: bool,
}

// The selected value is interpolated into a Codex TOML override. Accept new
// catalog tokens, but never command syntax or modes that start longer work.
fn valid_effort(effort: &str) -> bool {
    effort.len() <= 32
        && !matches!(effort, "persistent" | "ultracode")
        && effort.starts_with(|c: char| c.is_ascii_lowercase())
        && effort.split(['-', '_']).all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

pub(crate) fn supports_effort(efforts: &[String], effort: &str) -> bool {
    // An explicitly empty list means the model takes no effort override.
    if efforts.is_empty() {
        return effort.is_empty();
    }
    valid_effort(effort) && efforts.iter().any(|level| level == effort)
}

#[cfg(target_os = "macos")]
mod installed;
#[cfg(target_os = "macos")]
pub(crate) use installed::other_installs;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::{complete, discover, scan};

#[cfg(not(target_os = "macos"))]
pub(crate) fn discover(_: &str, _: &dyn Fn() -> bool) -> Result<Vec<ModelChoice>, String> {
    Err("개인 CLI 실험은 macOS에서만 사용할 수 있습니다.".into())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn complete(
    _: &str,
    _: &str,
    _: &str,
    _: &str,
    _: &dyn Fn() -> bool,
) -> Result<String, String> {
    Err("개인 CLI 실험은 macOS에서만 사용할 수 있습니다.".into())
}
