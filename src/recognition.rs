//! User-owned recognition preferences, separate from session audio, captions and model installs.
use crate::storage;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub(crate) struct LanguagePreference {
    pub bilingual: bool,
    forced: bool,
    error: Option<&'static str>,
    #[serde(skip)]
    dir: Option<PathBuf>,
}

impl LanguagePreference {
    pub fn load(dir: Option<PathBuf>, forced: bool) -> Self {
        let mut value = Self {
            bilingual: forced,
            forced,
            error: None,
            dir,
        };
        if !forced {
            let saved = value
                .dir
                .as_ref()
                .map(|dir| fs::read(dir.join("bilingual.json")));
            match saved {
                Some(Ok(bytes)) if bytes == b"true" => value.bilingual = true,
                Some(Ok(bytes)) if bytes == b"false" => (),
                Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => value.error = Some("음성 인식 언어 설정을 읽지 못해 영어로 시작합니다."),
            }
        }
        value
    }

    pub fn save(&mut self, bilingual: bool) {
        if self.forced || (self.bilingual == bilingual && self.error.is_none()) {
            return;
        }
        let saved = self.dir.as_ref().is_some_and(|dir| {
            storage::private_dir().recursive(true).create(dir).is_ok()
                && crate::models::atomic_write(
                    &dir.join("bilingual.json"),
                    if bilingual { b"true" } else { b"false" },
                )
                .is_ok()
        });
        if saved {
            self.bilingual = bilingual;
            self.error = None;
        } else {
            self.error =
                Some("음성 인식 언어를 저장하지 못했습니다. 폴더 권한과 여유 공간을 확인하세요.");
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
        let path = storage::data_dir()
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
