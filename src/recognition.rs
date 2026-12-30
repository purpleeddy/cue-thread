//! User-owned recognition preferences, separate from session audio, captions and model installs.
use crate::storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    En,
    #[default]
    Ko,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecognitionMode {
    #[default]
    En,
    Auto,
    Ko,
}

impl RecognitionMode {
    pub(crate) fn for_evaluation(
        args: &mut Vec<String>,
        english_target: bool,
    ) -> Result<Self, String> {
        let Some(index) = args.iter().position(|s| s == "--recognition") else {
            return Ok(
                if english_target || std::env::var("CUETHREAD_BILINGUAL").as_deref() == Ok("1") {
                    Self::Auto
                } else {
                    Self::En
                },
            );
        };
        let mode = match args.get(index + 1).map(String::as_str) {
            Some("auto") => Self::Auto,
            Some("ko") => Self::Ko,
            Some("en") => Self::En,
            _ => return Err("Expected --recognition auto, en or ko".into()),
        };
        args.drain(index..index + 2);
        Ok(mode)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Locale {
    En,
    Ko,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub target: Language,
    pub recognition: RecognitionMode,
    pub locale: Locale,
    pub show_original: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target: Language::Ko,
            recognition: RecognitionMode::En,
            locale: Locale::Ko,
            show_original: true,
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct PreviousTarget {
    recognition: RecognitionMode,
    show_original: bool,
}

#[derive(Serialize, Deserialize)]
struct StoredSettings {
    #[serde(flatten)]
    settings: Settings,
    other: Option<PreviousTarget>,
}

#[derive(Serialize)]
pub(crate) struct LanguagePreference {
    #[serde(flatten)]
    pub settings: Settings,
    system_language: Option<Language>,
    pub bilingual: bool,
    other: Option<PreviousTarget>,
    forced: bool,
    supported: bool,
    error: Option<&'static str>,
    #[serde(skip)]
    dir: Option<PathBuf>,
}

impl LanguagePreference {
    pub fn load(dir: Option<PathBuf>, forced: bool) -> Self {
        Self::load_with_system(dir, forced, None)
    }

    pub fn load_with_system(
        dir: Option<PathBuf>,
        forced: bool,
        system_language: Option<Language>,
    ) -> Self {
        let mut value = Self {
            system_language,
            settings: Settings::default(),
            other: None,
            bilingual: false,
            forced,
            supported: cfg!(target_os = "macos"),
            error: None,
            dir,
        };
        if let Some(dir) = &value.dir {
            match fs::read(dir.join("language.json")) {
                Ok(bytes) => match serde_json::from_slice(&bytes) {
                    Ok(StoredSettings { settings, other }) => {
                        value.settings = settings;
                        value.other = other;
                    }
                    Err(_) => value.error = Some("언어 설정을 읽지 못했습니다."),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    match fs::read(dir.join("bilingual.json")) {
                        Ok(bytes) if bytes == b"true" => {
                            value.settings.recognition = RecognitionMode::Auto
                        }
                        Ok(bytes) if bytes == b"false" => (),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            // Only the desktop app seeds a new profile. Legacy choices and
                            // evaluation runs retain their original recognition defaults.
                            if let Some(target) = system_language.filter(|_| value.supported) {
                                value.settings = Settings {
                                    target,
                                    locale: Locale::System,
                                    recognition: RecognitionMode::Auto,
                                    show_original: false,
                                };
                                if !value.persist(value.settings, None) {
                                    value.error = Some(
                                        "언어 설정을 저장하지 못했습니다. 폴더 권한과 여유 공간을 확인하세요.",
                                    );
                                }
                            }
                        }
                        _ => value.error = Some("언어 설정을 읽지 못했습니다."),
                    }
                }
                Err(_) => value.error = Some("언어 설정을 읽지 못했습니다."),
            }
        }
        if !value.supported {
            value.settings.recognition = RecognitionMode::En;
            value.settings.target = Language::Ko;
        }
        // Desktop troubleshooting overrides last only until the app exits.
        // Never restore a hidden fixed input, including the inactive target.
        if value.supported && system_language.is_some() {
            value.settings.recognition = RecognitionMode::Auto;
            if let Some(other) = &mut value.other {
                other.recognition = RecognitionMode::Auto;
            }
        }
        if forced {
            value.settings.recognition = RecognitionMode::Auto;
        }
        value.bilingual = value.settings.recognition == RecognitionMode::Auto;
        value
    }

    pub fn save(&mut self, bilingual: bool) {
        if !self.forced {
            self.update(
                Settings {
                    recognition: if bilingual {
                        RecognitionMode::Auto
                    } else {
                        RecognitionMode::En
                    },
                    ..self.settings
                },
                false,
            );
        }
    }

    fn persist(&self, saved: Settings, other: Option<PreviousTarget>) -> bool {
        self.dir.as_ref().is_some_and(|dir| {
            storage::private_dir().recursive(true).create(dir).is_ok()
                && crate::models::atomic_write(
                    &dir.join("language.json"),
                    &serde_json::to_vec(&StoredSettings {
                        settings: saved,
                        other,
                    })
                    .unwrap(),
                )
                .is_ok()
        })
    }

    pub fn update(&mut self, next: Settings, active: bool) {
        if (active || !self.supported || self.forced)
            && (next.target != self.settings.target
                || next.recognition != self.settings.recognition)
        {
            return;
        }
        if self.settings == next && self.error.is_none() {
            return;
        }
        let mut saved = next;
        if self.forced {
            saved.recognition = Self::load(self.dir.clone(), false).settings.recognition;
        }
        let other = if self.settings.target != next.target {
            Some(PreviousTarget {
                recognition: self.settings.recognition,
                show_original: self.settings.show_original,
            })
        } else {
            self.other
        };
        let mut stored_other = other;
        if self.supported && self.system_language.is_some() {
            saved.recognition = RecognitionMode::Auto;
            if let Some(previous) = &mut stored_other {
                previous.recognition = RecognitionMode::Auto;
            }
        }
        if self.persist(saved, stored_other) {
            self.settings = next;
            self.other = other;
            self.bilingual = next.recognition == RecognitionMode::Auto;
            self.error = None;
        } else {
            self.error =
                Some("언어 설정을 저장하지 못했습니다. 폴더 권한과 여유 공간을 확인하세요.");
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Vocabulary {
    pub enabled: bool,
    pub terms: Vec<(String, String)>,
}

impl Vocabulary {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.terms.len() > 8 {
            return Err("전문용어를 8개까지 등록할 수 있습니다.");
        }
        let mut seen = HashSet::new();
        let mut total = 0;
        for (term, translation) in &self.terms {
            if !term.bytes().any(|b| b.is_ascii_alphabetic())
                || term.len() > 60
                || term.trim() != term
                || term
                    .bytes()
                    .any(|c| !c.is_ascii_alphanumeric() && !b" .-+_#'&/".contains(&c))
                || term.contains("://")
                || term.to_ascii_lowercase().contains("www.")
            {
                return Err(
                    "영어 이름이나 용어를 60자 이내로 입력하세요. 이메일과 링크는 제외하세요.",
                );
            }
            if translation.len() > 120
                || translation.trim() != translation
                || translation.chars().any(char::is_control)
            {
                return Err("한국어 표기를 한 줄로 짧게 입력하세요 (한글 기준 최대 40자).");
            }
            if !seen.insert(term.to_ascii_lowercase()) {
                return Err("같은 영어 용어가 두 번 들어 있습니다.");
            }
            total += term.len() + 2;
        }
        if total > 162 {
            return Err("영어 용어는 쉼표와 공백을 포함해 모두 160자 이내로 입력하세요.");
        }
        Ok(())
    }

    pub fn load() -> Result<Self, &'static str> {
        Self::load_from(storage::data_dir().as_deref())
    }

    pub(crate) fn load_from(dir: Option<&Path>) -> Result<Self, &'static str> {
        let path = dir
            .ok_or("설정 폴더를 찾지 못했습니다.")?
            .join("vocabulary.json");
        match fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Ok(bytes) if bytes.len() <= 8192 => {
                let v: Self = serde_json::from_slice(&bytes)
                    .map_err(|_| "저장된 용어집 형식을 확인하세요.")?;
                v.validate()?;
                Ok(v)
            }
            _ => Err("저장된 용어집을 읽지 못했습니다."),
        }
    }

    pub fn save(&self) -> Result<(), &'static str> {
        self.validate()?;
        self.write_to(&storage::data_dir().ok_or("설정 폴더를 찾지 못했습니다.")?)
            .map_err(|_| "용어집을 저장하지 못했습니다. 폴더 권한과 여유 공간을 확인하세요.")
    }

    fn write_to(&self, dir: &Path) -> std::io::Result<()> {
        storage::private_dir().recursive(true).create(dir)?;
        let tmp = dir.join(format!(".vocabulary-{}.tmp", std::process::id()));
        let mut f = storage::private_file_options()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        let result = (|| {
            f.write_all(&serde_json::to_vec(self)?)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, dir.join("vocabulary.json"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_terms_are_local_bounded_and_unique() {
        let mut v = Vocabulary {
            enabled: true,
            terms: vec![("CueThread".into(), "큐스레드".into())],
        };
        assert!(v.validate().is_ok());
        for bad in [
            "cuethread",
            "555555",
            "a@b.io",
            "two\nwords",
            "www.test.org",
            "<tag>",
        ] {
            v.terms.push((bad.into(), String::new()));
            assert!(v.validate().is_err());
            v.terms.pop();
        }
        v.terms.push(("WebRTC".into(), String::new()));
        let dir = std::env::temp_dir().join(format!("cue-test-vocab-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        v.write_to(&dir).unwrap();
        v.enabled = false;
        v.write_to(&dir).unwrap();
        let bytes = fs::read(dir.join("vocabulary.json")).unwrap();
        assert_eq!(serde_json::from_slice::<Vocabulary>(&bytes).unwrap(), v);
        fs::remove_file(dir.join("vocabulary.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
