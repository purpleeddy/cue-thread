use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{INVALID, RESERVE, Result, check};

#[derive(Deserialize)]
pub(super) struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
}

#[derive(Deserialize)]
pub(super) struct Part {
    pub files: Vec<Entry>,
    #[serde(default)]
    model_name: String,
}

impl Part {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

pub(super) struct Profile {
    pub id: String,
    // The first component is the recognizer and the second is the translator.
    // The speaker profile has only one component.
    pub keys: Vec<String>,
    pub details: Value,
}

impl Profile {
    pub fn reviewed(&self) -> bool {
        self.details["approved_from"]
            .as_u64()
            .zip(self.details["approved_until"].as_u64())
            .is_some_and(|(start, end)| (start..end).contains(&super::updates::now()))
    }

    pub fn can_fetch(&self) -> bool {
        // A matching review can change the label of a bundled trial. Its
        // download pin still belongs to the app after the review expires.
        self.details["access"] == "experimental"
            || (self.details.get("approved_from").is_none()
                && self.details.get("approved_until").is_none())
            || self.reviewed()
    }

    pub fn speaker(&self) -> bool {
        self.id == "speaker"
    }
}

pub(super) struct Catalog {
    pub profiles: Vec<Profile>,
    pub parts: BTreeMap<String, Part>,
}

pub(super) fn name(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !value.ends_with('.')
}

pub(super) fn digest(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl Catalog {
    pub fn parse(data: &Value) -> Result<Self> {
        let parts: BTreeMap<String, Part> =
            serde_json::from_value(data["components"].clone()).map_err(|_| INVALID)?;
        let mut names = BTreeSet::new();
        let mut size = RESERVE;
        for (key, part) in &parts {
            check(
                name(key) && names.insert(key.to_ascii_lowercase()) && !part.files.is_empty(),
                INVALID,
            )?;
            let mut files = BTreeSet::new();
            for file in &part.files {
                check(
                    name(&file.path)
                        && files.insert(file.path.to_ascii_lowercase())
                        && file.size > 0
                        && digest(&file.sha256, 64)
                        && file.url.starts_with("https://")
                        && file.url.parse::<ureq::http::Uri>().is_ok_and(|uri| {
                            uri.host().is_some_and(|host| !host.is_empty())
                                && uri.authority().is_some_and(|a| !a.as_str().contains('@'))
                        }),
                    INVALID,
                )?;
                size = size.checked_add(file.size).ok_or(INVALID)?;
            }
        }
        let mut profiles = Vec::new();
        let mut ids = BTreeSet::from(["speaker".to_owned()]);
        for item in data["profiles"].as_array().ok_or(INVALID)? {
            let id = item["id"].as_str().ok_or(INVALID)?;
            check(name(id) && ids.insert(id.to_ascii_lowercase()), INVALID)?;
            let mut keys = Vec::new();
            for field in ["qwen", "hy"] {
                let key = item[field].as_str().ok_or(INVALID)?;
                check(key != "speaker" && parts.contains_key(key), INVALID)?;
                keys.push(key.to_owned());
            }
            check(keys[0] != keys[1], INVALID)?;
            profiles.push(Profile {
                id: id.to_owned(),
                keys,
                details: item.clone(),
            });
        }
        let speaker = parts.get("speaker").ok_or(INVALID)?;
        profiles.push(Profile {
            id: "speaker".into(),
            keys: vec!["speaker".into()],
            details: json!({
                "id":"speaker", "name":"화자 구분", "model_name":speaker.model_name,
                "asr":"", "translation":""
            }),
        });
        Ok(Self { profiles, parts })
    }

    pub fn profile(&self, id: &str) -> Result<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "등록되지 않은 모델입니다.".into())
    }
}
