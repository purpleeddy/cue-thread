//! Optional, signed additions to the built-in catalog. A refresh only stages
//! metadata. An app launch promotes the staged file under a separate lock.
use super::{INVALID, Result, catalog::digest, check, files, transfer::Https};
use ring::signature;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    path::PathBuf,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86_400;
const LIMIT: u64 = 64 * 1024;
const ACTIVE: &str = "current.json";
const MIRROR: &str = "verified.json";
const PENDING: &str = "pending.json";

// Supported file formats, shared with the offline evidence checker. These
// entries have no download pins and cannot make a model available by themselves.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    pub name: String,
    pub checkpoint: String,
    pub precision: String,
}

static VARIANTS: LazyLock<BTreeMap<String, Variant>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../support/whisper/variants.json")).unwrap_or_default()
});

// Whisper files are shared by the desktop and portable catalogs. Check every
// platform before an incompatible row can enter the append-only history.
static BUNDLED: LazyLock<Option<Map<String, Value>>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Catalog {
        components: Map<String, Value>,
    }
    let mut base: Catalog =
        serde_json::from_str(include_str!("../../../support/catalog.json")).ok()?;
    base.components.retain(|id, _| Variant::get(id).is_some());
    Some(base.components)
});

impl Variant {
    pub fn get(model: &str) -> Option<&'static Self> {
        VARIANTS.get(model)
    }
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub model: String,
    pub translator: String,
    pub platform: String,
    pub revision: String,
    pub sha256: String,
    pub size: u64,
    evidence_sha256: String,
}

impl Entry {
    pub fn variant(&self) -> Option<&'static Variant> {
        Variant::get(&self.model)
    }

    pub fn files(&self) -> Option<Value> {
        let variant = self.variant()?;
        let precision = variant.precision.to_ascii_lowercase();
        let url = format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{}/ggml-{}-{precision}.bin?download=true",
            self.revision, variant.checkpoint
        );
        Some(json!([{"path":"model.bin","size":self.size,"sha256":self.sha256,"url":url}]))
    }

    pub fn matches_component(&self, part: &Value) -> bool {
        self.variant().is_some_and(|variant| {
            part["adapter"] == "whisper"
                && part["checkpoint"] == variant.checkpoint
                && part["info"]["precision"] == variant.precision
                && self.files().is_some_and(|files| part["files"] == files)
        })
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    schema: u32,
    serial: u64,
    pub issued: u64,
    pub expires: u64,
    pub entries: Vec<Entry>,
}

impl Release {
    fn valid(&self) -> bool {
        let Some(bundled) = BUNDLED.as_ref() else {
            return false;
        };
        if self.schema != 1
            || self.serial == 0
            || self.issued >= self.expires
            || self.expires - self.issued > 90 * DAY
            || self.entries.len() > VARIANTS.len() * 3 * 2
        {
            return false;
        }
        let mut seen = HashSet::new();
        let mut evidence = BTreeMap::new();
        self.entries.iter().all(|e| {
            // A reviewed run may compare multiple recognizers, but uses a
            // single executable target and the same translation checkpoint.
            let scope = (&e.platform, &e.translator);
            e.variant().is_some()
                && matches!(e.translator.as_str(), "hy18q4" | "hy18q8")
                && matches!(
                    e.platform.as_str(),
                    "macos-aarch64" | "windows-x86_64" | "linux-x86_64"
                )
                && digest(&e.revision, 40)
                && digest(&e.sha256, 64)
                && digest(&e.evidence_sha256, 64)
                && (100_000_000..=1_000_000_000).contains(&e.size)
                && bundled
                    .get(&e.model)
                    .is_none_or(|part| e.matches_component(part))
                && seen.insert((&e.model, &e.translator, &e.platform))
                && *evidence.entry(&e.evidence_sha256).or_insert(scope) == scope
                && self.entries.iter().all(|other| {
                    other.model != e.model
                        || (other.revision == e.revision
                            && other.sha256 == e.sha256
                            && other.size == e.size)
                })
        })
    }

    fn newer_than(&self, current: &Self) -> bool {
        self.serial > current.serial
            && self.issued >= current.issued
            && self.entries.starts_with(&current.entries)
    }
}

fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    digest(s, 2 * N)
        .then(|| std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()))
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub struct Channel {
    root: PathBuf,
    public_key: [u8; 32],
}

impl Channel {
    /// A build without the public key neither reads a remote cache nor contacts GitHub.
    pub fn configured(root: PathBuf) -> Option<Self> {
        Some(Self {
            root,
            public_key: hex(option_env!("CUETHREAD_CATALOG_PUBLIC_KEY")?)?,
        })
    }

    fn verify(&self, envelope: &Value) -> Result<Release> {
        check(
            envelope.as_object().is_some_and(|obj| obj.len() == 2),
            INVALID,
        )?;
        let payload = envelope["payload"].as_str().ok_or(INVALID)?;
        let sig = envelope["signature"]
            .as_str()
            .and_then(hex::<64>)
            .ok_or(INVALID)?;
        signature::UnparsedPublicKey::new(&signature::ED25519, self.public_key)
            .verify(payload.as_bytes(), &sig)
            .map_err(|_| INVALID)?;
        let release: Release = serde_json::from_str(payload).map_err(|_| INVALID)?;
        check(release.valid(), INVALID)?;
        Ok(release)
    }

    fn read(&self, file: &str) -> Result<Option<(Release, Value)>> {
        files::check_root(&self.root)?;
        files::read_json(&self.root.join(file), LIMIT)?
            .map(|v| self.verify(&v).map(|release| (release, v)))
            .transpose()
    }

    // Two complete signed copies preserve the high-water mark across a torn
    // update or loss of one file. Never use the network to reset both.
    fn floor(&self, repair: bool) -> Result<Option<Release>> {
        let (verified, stale) = match (self.read(ACTIVE), self.read(MIRROR)) {
            (Ok(Some(a)), Ok(Some(b))) if a.0 == b.0 => return Ok(Some(a.0)),
            (Ok(Some(a)), Ok(Some(b))) => {
                if a.0.newer_than(&b.0) {
                    (a, MIRROR)
                } else {
                    check(b.0.newer_than(&a.0), INVALID)?;
                    (b, ACTIVE)
                }
            }
            (Ok(Some(a)), _) => (a, MIRROR),
            (_, Ok(Some(b))) => (b, ACTIVE),
            (Ok(None), Ok(None)) => return Ok(None),
            _ => return Err(INVALID.into()),
        };
        if repair {
            files::atomic_json(&self.root.join(stale), &verified.1)?;
        }
        Ok(Some(verified.0))
    }

    /// Keep earlier approved IDs readable when offline, even after expiry.
    pub fn current(&self) -> Option<Release> {
        self.floor(false).ok().flatten()
    }

    pub fn refresh(&self) {
        let _ = self.stage(now(), || Https::approved_catalog(LIMIT));
    }

    fn stage(&self, at: u64, fetch: impl FnOnce() -> Result<Vec<u8>>) -> Result<()> {
        files::check_root(&self.root)?;
        files::mkdir(&self.root)?;
        let _guard = files::lock(&self.root)?;
        let stamp = self.root.join("checked.json");
        if files::read_json(&stamp, 64)
            .ok()
            .flatten()
            .and_then(|s| s.as_u64())
            .is_some_and(|last| last <= at && at - last < DAY)
        {
            return Ok(());
        }
        files::atomic_json(&stamp, &at.into())?;
        let raw = fetch()?;
        check((raw.len() as u64) < LIMIT, INVALID)?;
        let envelope: Value = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        let next = self.verify(&envelope)?;
        check(next.issued <= at && at < next.expires, INVALID)?;
        let staged = self
            .read(PENDING)
            .ok()
            .flatten()
            .map(|(release, _)| release);
        for current in [self.floor(false)?, staged].into_iter().flatten() {
            check(next.newer_than(&current), INVALID)?;
        }
        files::atomic_json(&self.root.join(PENDING), &envelope)
    }

    /// The first desktop host promotes staged metadata. Concurrent windows
    /// share the same catalog, even across long checks and their final scans.
    #[must_use]
    pub fn session(&self) -> Option<File> {
        self.enter(now()).ok()
    }

    fn enter(&self, at: u64) -> Result<File> {
        files::check_root(&self.root)?;
        files::mkdir(&self.root)?;
        let session = files::lock_file(&self.root.join(".session.lock"))?;
        if session.try_lock().is_ok() {
            let _ = self.activate(at);
            session.unlock()?;
        }
        session.lock_shared()?;
        Ok(session)
    }

    fn activate(&self, at: u64) -> Result<()> {
        files::check_root(&self.root)?;
        if !files::directory(&self.root)? {
            return Ok(());
        }
        let _guard = files::lock(&self.root)?;
        let current = self.floor(true)?;
        if let Ok(Some((next, envelope))) = self.read(PENDING)
            && next.issued <= at
            && at < next.expires
            && current.is_none_or(|current| next.newer_than(&current))
        {
            files::atomic_json(&self.root.join(MIRROR), &envelope)?;
            files::atomic_json(&self.root.join(ACTIVE), &envelope)?;
        }
        files::unlink(&self.root.join(PENDING))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    fn fixture(dir: &tempfile::TempDir) -> (Channel, Ed25519KeyPair) {
        let bytes = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap();
        let feed = Channel {
            root: dir.path().join("index"),
            public_key: pair.public_key().as_ref().try_into().unwrap(),
        };
        (feed, pair)
    }

    fn row(model: &str) -> Value {
        let file = &BUNDLED.as_ref().unwrap()[model]["files"][0];
        let (_, revision) = file["url"]
            .as_str()
            .unwrap()
            .split_once("/resolve/")
            .unwrap();
        json!({"model":model,"translator":"hy18q4","platform":"windows-x86_64",
            "sha256":file["sha256"],"revision":revision.split('/').next().unwrap(),"size":file["size"],
            "evidence_sha256":"c".repeat(64)})
    }

    fn document(serial: u64) -> Value {
        json!({"schema":1,"serial":serial,"issued":DAY,"expires":DAY*30,
            "entries":[row("wsmallq8")]})
    }

    fn sign(key: &Ed25519KeyPair, body: &Value) -> Value {
        let payload = body.to_string();
        let sig = key
            .sign(payload.as_bytes())
            .as_ref()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        json!({"payload":payload,"signature":sig})
    }

    #[test]
    fn signed_data_still_cannot_supply_paths_engines_or_unsupported_pairs() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let (_, other) = fixture(&dir);
        let good = document(1);
        assert!(channel.verify(&sign(&key, &good)).is_ok());
        assert!(channel.verify(&sign(&other, &good)).is_err());
        let mut tampered = sign(&key, &good);
        tampered["payload"] = document(5).to_string().into();
        assert!(channel.verify(&tampered).is_err());
        for (field, value) in [
            ("url", json!("https://example.invalid/a")),
            ("path", json!("../model.bin")),
            ("model", json!("unknown")),
            ("translator", json!("speaker")),
            ("platform", json!("*")),
            ("evidence_sha256", Value::Null),
            ("revision", json!("main")),
            ("sha256", json!("A".repeat(64))),
            ("size", json!(u64::MAX)),
        ] {
            let mut body = document(1);
            body["entries"][0][field] = value;
            assert!(channel.verify(&sign(&key, &body)).is_err(), "{field}");
        }
        for invalid in [
            json!({"schema":2}),
            json!({"issued":DAY*31}),
            json!({"expires":DAY*92}),
        ] {
            let mut body = document(1);
            body.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(channel.verify(&sign(&key, &body)).is_err());
        }
        let mut body = document(1);
        let mut row = body["entries"][0].clone();
        body["entries"].as_array_mut().unwrap().push(row.clone());
        assert!(channel.verify(&sign(&key, &body)).is_err());
        row["sha256"] = "f".repeat(64).into();
        row["platform"] = "macos-aarch64".into();
        body["entries"][1] = row;
        assert!(channel.verify(&sign(&key, &body)).is_err());
    }

    #[test]
    fn evidence_cannot_move_to_another_platform_or_translator() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let mut body = document(1);
        body["entries"]
            .as_array_mut()
            .unwrap()
            .push(row("wmediumq5"));
        assert!(channel.verify(&sign(&key, &body)).is_ok());
        for (field, value) in [("platform", "linux-x86_64"), ("translator", "hy18q8")] {
            let mut changed = body.clone();
            changed["entries"][1][field] = value.into();
            assert!(channel.verify(&sign(&key, &changed)).is_err());
            changed["entries"][1]["evidence_sha256"] = "e".repeat(64).into();
            assert!(channel.verify(&sign(&key, &changed)).is_ok());
        }
    }

    #[test]
    fn a_signed_pin_collision_never_displaces_reviews_or_blocks_correction() {
        for (field, value) in [
            ("revision", json!("b".repeat(40))),
            ("sha256", json!("a".repeat(64))),
            ("size", json!(500_000_000)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (channel, key) = fixture(&dir);
            let publish = |at, doc: &Value| {
                channel.stage(at, || Ok(sign(&key, doc).to_string().into_bytes()))
            };
            publish(DAY, &document(1)).unwrap();
            channel.activate(DAY).unwrap();

            let mut next = document(2);
            next["entries"]
                .as_array_mut()
                .unwrap()
                .push(row("wmediumq5"));
            let mut conflict = next.clone();
            conflict["entries"][1][field] = value;
            assert!(publish(DAY * 2, &conflict).is_err(), "{field}");
            let pending = channel.root.join(PENDING);
            assert!(!pending.exists());

            // A previous build could already have staged the conflicting row.
            files::atomic_json(&pending, &sign(&key, &conflict)).unwrap();
            channel.activate(DAY * 2).unwrap();
            assert!(!pending.exists());
            assert_eq!(channel.current().unwrap().serial, 1);

            // A stale pending copy must also be ignored during refresh.
            files::atomic_json(&pending, &sign(&key, &conflict)).unwrap();
            next["serial"] = 3.into();
            publish(DAY * 3, &next).unwrap();
            assert_eq!(channel.current().unwrap().serial, 1);
            channel.activate(DAY * 3).unwrap();
            let corrected = channel.current().unwrap();
            assert_eq!(corrected.serial, 3);
            assert_eq!(corrected.entries.len(), 2);
        }
    }

    #[test]
    fn staged_and_current_catalogs_are_monotonic_and_immutable() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let publish =
            |at, doc: Value| channel.stage(at, || Ok(sign(&key, &doc).to_string().into_bytes()));
        channel.activate(DAY).unwrap();
        assert!(!channel.root.exists());
        publish(DAY, document(2)).unwrap();
        assert!(channel.current().is_none());
        channel
            .stage(DAY + 1, || panic!("one request per day"))
            .unwrap();
        assert!(publish(DAY * 2, document(1)).is_err());
        channel.activate(DAY * 2).unwrap();
        assert_eq!(channel.current().unwrap().serial, 2);
        for (time, doc) in [(3, document(1)), (4, document(2))] {
            assert!(publish(DAY * time, doc).is_err());
        }
        let mut replaced = document(3);
        replaced["entries"][0]["revision"] = "f".repeat(40).into();
        assert!(publish(DAY * 5, replaced).is_err());
        let mut removed = document(3);
        removed["entries"] = json!([]);
        assert!(publish(DAY * 6, removed).is_err());
        let mut appended = document(3);
        let mut next = appended["entries"][0].clone();
        next["platform"] = "linux-x86_64".into();
        next["evidence_sha256"] = "e".repeat(64).into();
        appended["entries"].as_array_mut().unwrap().push(next);
        publish(DAY * 7, appended).unwrap();
        assert_eq!(channel.current().unwrap().serial, 2);
        channel.activate(DAY * 7).unwrap();
        assert_eq!(channel.current().unwrap().entries.len(), 2);
    }

    #[test]
    fn failures_and_expiry_never_replace_the_last_verified_cache() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let published = |serial| sign(&key, &document(serial)).to_string().into_bytes();
        channel.stage(DAY, || Ok(published(1))).unwrap();
        channel.activate(DAY).unwrap();
        assert!(channel.stage(DAY * 2, || Err(INVALID.into())).is_err());
        channel
            .stage(DAY * 2 + 1, || panic!("retry too early"))
            .unwrap();
        assert!(
            channel
                .stage(DAY * 3, || Ok(vec![0; LIMIT as usize]))
                .is_err()
        );
        channel.stage(DAY * 4, || Ok(published(2))).unwrap();
        channel.activate(DAY * 30).unwrap();
        assert!(channel.stage(DAY * 30, || Ok(published(2))).is_err());
        assert_eq!(channel.current().unwrap().serial, 1);
        files::atomic_json(&channel.root.join(PENDING), &json!({"payload":"bad"})).unwrap();
        channel.activate(DAY * 30).unwrap();
        assert!(!channel.root.join(PENDING).exists());
        assert_eq!(channel.current().unwrap().serial, 1);
        std::fs::write(channel.root.join(ACTIVE), b"{").unwrap();
        assert_eq!(channel.current().unwrap().serial, 1);
        std::fs::write(channel.root.join(MIRROR), b"{").unwrap();
        assert!(channel.current().is_none());
        assert!(channel.stage(DAY * 31, || Ok(published(1))).is_err());
    }

    #[test]
    fn recover_cache_damage_without_resetting_the_serial_floor() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let next = |v| Ok(sign(&key, &document(v)).to_string().into_bytes());
        channel.stage(DAY, || next(5)).unwrap();
        channel.activate(DAY).unwrap();
        for file in [ACTIVE, PENDING, "checked.json"] {
            std::fs::write(channel.root.join(file), b"{").unwrap();
        }
        assert!(channel.stage(DAY * 2, || next(4)).is_err());
        assert_eq!(channel.current().unwrap().serial, 5);
        channel.stage(DAY * 3, || next(6)).unwrap();
        channel.activate(DAY * 3).unwrap();
        assert_eq!(channel.read(ACTIVE).unwrap().unwrap().0.serial, 6);
        assert_eq!(channel.read(MIRROR).unwrap().unwrap().0.serial, 6);
        std::fs::write(channel.root.join(MIRROR), next(5).unwrap()).unwrap();
        assert_eq!(channel.current().unwrap().serial, 6);
    }

    #[test]
    fn restarting_after_one_write_repairs_the_older_copy_before_discarding_pending() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let next = |v| Ok(sign(&key, &document(v)).to_string().into_bytes());
        channel.stage(DAY, || next(5)).unwrap();
        channel.activate(DAY).unwrap();
        channel.stage(DAY * 2, || next(6)).unwrap();
        std::fs::copy(channel.root.join(PENDING), channel.root.join(MIRROR)).unwrap();
        channel.activate(DAY * 2).unwrap();
        assert!(!channel.root.join(PENDING).exists());
        std::fs::write(channel.root.join(MIRROR), b"{").unwrap();
        assert_eq!(channel.current().unwrap().serial, 6);
        channel.activate(DAY * 3).unwrap();
        std::fs::remove_file(channel.root.join(ACTIVE)).unwrap();
        assert_eq!(channel.current().unwrap().serial, 6);
    }

    #[test]
    fn opening_a_second_window_never_changes_the_running_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let (channel, key) = fixture(&dir);
        let first = channel.enter(DAY).unwrap();
        channel
            .stage(DAY, || {
                Ok(sign(&key, &document(1)).to_string().into_bytes())
            })
            .unwrap();
        let second = channel.enter(DAY).unwrap();
        drop(first);
        let third = channel.enter(DAY).unwrap();
        assert!(channel.current().is_none());
        drop((second, third));
        let _relaunched = channel.enter(DAY).unwrap();
        assert_eq!(channel.current().unwrap().serial, 1);
    }
}
