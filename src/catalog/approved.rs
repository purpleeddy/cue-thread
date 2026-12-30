//! A release can only review or add known direct-selection pairs. All executable paths,
//! engine choices, URL origins and display strings are determined by the app.
use cue_model_store::updates::{Channel, Release, Variant};
use serde_json::{Value, json};
use std::sync::LazyLock;

static CHANNEL: LazyLock<Option<Channel>> =
    LazyLock::new(|| Channel::configured(crate::storage::data_dir()?.join("ModelCatalog")));

pub(crate) fn enabled() -> bool {
    CHANNEL.is_some()
}

pub(crate) fn on_launch() -> Option<std::fs::File> {
    CHANNEL.as_ref()?.session()
}

pub(crate) fn refresh() {
    if let Some(channel) = &*CHANNEL {
        let _ = std::thread::Builder::new()
            .name("catalog".into())
            .spawn(|| channel.refresh());
    }
}

pub(super) fn load(base: Value) -> Value {
    let Some(release) = CHANNEL.as_ref().and_then(Channel::current) else {
        return base;
    };
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    merge(base.clone(), release, &platform).unwrap_or(base)
}

fn merge(mut data: Value, release: Release, platform: &str) -> Option<Value> {
    for entry in release.entries.iter().filter(|e| e.platform == platform) {
        let Variant {
            name,
            checkpoint,
            precision,
        } = entry.variant()?;
        let variant = format!("{name} {precision}");
        let parts = data["components"].as_object_mut()?;
        // A bundled model can also carry local scores. Preserve them and
        // reject a different revision, file pin or runtime for the same ID.
        if let Some(part) = parts.get(&entry.model) {
            if !entry.matches_component(part) {
                return None;
            }
        } else {
            let asr = json!({
                "adapter":"whisper","checkpoint":checkpoint,
                "info":{"family":"Whisper","variant":variant,"publisher":"OpenAI","runtime":"whisper.cpp",
                        "precision":precision,"license":"MIT","languages":["en","ko"]},
                "files":entry.files()?
            });
            parts.insert(entry.model.clone(), asr);
        }
        let mt = &parts.get(&entry.translator)?["info"];
        let translation = format!("{} {}", mt["family"].as_str()?, mt["variant"].as_str()?);
        let id = format!("{}_{}", entry.model, entry.translator);
        if let Some(existing) = data["profiles"]
            .as_array_mut()?
            .iter_mut()
            .find(|p| p["id"] == id)
        {
            if existing["qwen"] != entry.model || existing["hy"] != entry.translator {
                return None;
            }
            if existing["access"] == "experimental" || existing.get("approved_until").is_some() {
                existing["approved_from"] = release.issued.into();
                existing["approved_until"] = release.expires.into();
            }
            continue;
        }
        let detail = data["profiles"]
            .as_array()?
            .iter()
            .find(|p| p["qwen"] == "wsmall" && p["hy"] == entry.translator)?["detail"]
            .as_str()?;
        let profile = json!({
            "id":id, "access":"manual",
            "name":format!("Whisper {variant} · {}", translation.strip_prefix("Hy-MT3 ")?),
            "asr":format!("Whisper {variant}"),"translation":translation,
            "qwen":entry.model, "hy":entry.translator,
            "description":format!("Whisper {variant}"), "detail":detail,
            "approved_from":release.issued, "approved_until":release.expires
        });
        data["profiles"].as_array_mut()?.push(profile);
    }
    super::validate(&data, !platform.starts_with("macos-"))?;
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn release() -> Release {
        let row = |platform, model, translator, bytes| {
            json!({"model":model,"translator":translator,"platform":platform,
                "sha256":"a".repeat(64),"revision":"b".repeat(40),"size":bytes,
                "evidence_sha256":"c".repeat(64)})
        };
        serde_json::from_value(json!({
            "schema":1,"serial":1,"issued":1,"expires":50,
            "entries":[row("windows-x86_64","wsmallq8","hy18q4",264_464_607),
                       row("macos-aarch64","turboq5","hy18q4",574_041_195),
                       row("macos-aarch64","turboq5","hy18q8",574_041_195)]
        }))
        .unwrap()
    }

    fn legacy(portable: bool) -> Value {
        let mut base = catalog::test_catalog(portable);
        base["profiles"]
            .as_array_mut()
            .unwrap()
            .retain(|p| p.get("access").is_none());
        base["components"]
            .as_object_mut()
            .unwrap()
            .retain(|id, _| Variant::get(id).is_none());
        base
    }

    #[test]
    fn reviewing_a_bundled_pair_preserves_its_pin_and_never_promotes_neighbors() {
        let mut base = catalog::test_catalog(false);
        base["components"]["turboq5"]["info"]["benchmark"] = json!({"verified":true});
        let mut update = release();
        update.entries.retain(|e| e.translator == "hy18q4");
        let file = &base["components"]["turboq5"]["files"][0];
        let entry = update
            .entries
            .iter_mut()
            .find(|e| e.model == "turboq5")
            .unwrap();
        entry.sha256 = file["sha256"].as_str().unwrap().into();
        entry.revision = file["url"]
            .as_str()
            .unwrap()
            .split("/resolve/")
            .nth(1)
            .unwrap()[..40]
            .into();
        let merged = merge(base.clone(), update, "macos-aarch64").unwrap();
        let pair = base["profiles"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["id"] == "turboq5_hy18q4")
            .unwrap();
        pair["approved_from"] = 1.into();
        pair["approved_until"] = 50.into();
        assert!(!catalog::recommendable(pair));
        assert_eq!(merged, base);
        assert!(merge(merged, release(), "macos-aarch64").is_none());
    }

    #[test]
    fn adds_only_approved_pairs_without_repointing_existing_ids() {
        for (platform, portable, extra, key) in [
            ("macos-aarch64", false, 2, "turboq5"),
            ("windows-x86_64", true, 1, "wsmallq8"),
            ("linux-x86_64", true, 0, ""),
        ] {
            let base = legacy(portable);
            let merged = merge(base.clone(), release(), platform).unwrap();
            let profiles = merged["profiles"].as_array().unwrap();
            let built_in = base["profiles"].as_array().unwrap();
            assert!(profiles.starts_with(built_in));
            assert_eq!(profiles.len(), built_in.len() + extra);
            for (name, component) in base["components"].as_object().unwrap() {
                assert_eq!(&merged["components"][name], component);
            }
            if extra == 0 {
                assert_eq!(merged, base);
                continue;
            }
            assert_eq!(
                merged["components"].as_object().unwrap().len(),
                base["components"].as_object().unwrap().len() + 1
            );
            for p in &profiles[built_in.len()..] {
                assert_eq!(p["qwen"], key);
                assert_eq!(p["access"], "manual");
                assert!(!catalog::recommendable(p));
                assert_eq!(p["approved_from"], 1);
                assert_eq!(p["approved_until"], 50);
                assert!(!p["detail"].as_str().unwrap().is_empty());
                assert_eq!(
                    catalog::preview_version(&merged, key),
                    Some(if portable {
                        "windowed-preview-v5"
                    } else {
                        "windowed-preview-v4"
                    })
                );
                assert!(!catalog::PRESETS.contains(&p["id"].as_str().unwrap()));
                assert!(catalog::runtime_bytes(&merged, p["id"].as_str().unwrap()).is_some());
            }
            assert!(merged["components"][key]["info"]["benchmark"].is_null());
            let url = merged["components"][key]["files"][0]["url"]
                .as_str()
                .unwrap();
            assert!(url.starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/"));
            assert!(url.ends_with(if portable {
                "ggml-small-q8_0.bin?download=true"
            } else {
                "ggml-large-v3-turbo-q5_0.bin?download=true"
            }));
            assert_eq!(merge(merged.clone(), release(), platform).unwrap(), merged);
        }
    }

    #[test]
    fn rejects_a_component_collision_or_missing_translator_as_a_unit() {
        let mut base = legacy(false);
        base["components"]["turboq5"] = base["components"]["wsmall"].clone();
        assert!(merge(base, release(), "macos-aarch64").is_none());
        let mut base = legacy(false);
        base["components"].as_object_mut().unwrap().remove("hy18q8");
        assert!(merge(base, release(), "macos-aarch64").is_none());
    }
}
