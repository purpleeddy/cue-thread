//! Device-local evidence. Never store transcripts, audio, file paths or meeting IDs here.
use super::{
    Result,
    benchmark::{FINGERPRINT, Sample},
};
use crate::pipeline::{Phase, Pipeline, Usage};
use crate::{
    catalog,
    device::Device,
    models,
    recognition::{Language, RecognitionMode},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::Path,
};

const FILE: &str = "performance.json";
const REVISION: u32 = 8;
const MAX_RECORDS: usize = 128;
const MAX_SESSIONS: usize = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize)]
pub(crate) struct Context {
    pub target: Language,
    pub recognition: RecognitionMode,
    pub inputs: u8,
    pub speaker: bool,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            target: Language::Ko,
            recognition: RecognitionMode::En,
            inputs: 1,
            speaker: false,
        }
    }
}

impl Context {
    // A fixed language matching the target only exercises passthrough. Test
    // translation and passthrough in Auto, without relabeling live sessions.
    pub(super) fn sample(self) -> Self {
        let recognition = match (self.target, self.recognition) {
            (Language::En, RecognitionMode::En) | (Language::Ko, RecognitionMode::Ko) => {
                RecognitionMode::Auto
            }
            (_, recognition) => recognition,
        };
        Self {
            recognition,
            inputs: 1,
            speaker: false,
            ..self
        }
    }

    // SHA-256 verification still runs in the installer. This hash only scopes cached observations.
    fn key(self, catalog: &Value, id: &str) -> Option<u64> {
        let profile = catalog["profiles"]
            .as_array()?
            .iter()
            .find(|p| p["id"] == id)?;
        let mut hash = DefaultHasher::new();
        (
            self,
            *FINGERPRINT,
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
            .hash(&mut hash);
        let pair = [profile["qwen"].as_str()?, profile["hy"].as_str()?];
        for key in pair.into_iter().chain(self.speaker.then_some("speaker")) {
            key.hash(&mut hash);
            for file in catalog["components"][key]["files"].as_array()? {
                (file["path"].as_str()?, file["sha256"].as_str()?).hash(&mut hash);
            }
        }
        Some(hash.finish())
    }
}

#[derive(Serialize, Deserialize)]
enum Check {
    Passed(Sample),
    Failed,
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    key: u64,
    check: Option<Check>,
    sessions: VecDeque<Usage>,
}

impl Record {
    fn valid(&self) -> bool {
        self.sessions.len() <= MAX_SESSIONS
            && self.sessions.iter().all(Usage::valid)
            && !matches!(&self.check, Some(Check::Passed(sample)) if !sample.valid())
    }

    fn usage(&self) -> Option<(&'static str, Option<&'static str>)> {
        if self.sessions.len() >= 3
            && self
                .sessions
                .iter()
                .map(|s| u64::from(s.seconds))
                .sum::<u64>()
                >= 1800
        {
            // Ignore isolated stalls and single anomalous meetings.
            let repeated = |stage: fn(&Usage) -> u32| {
                self.sessions
                    .iter()
                    .rev()
                    .take(3)
                    .filter(|s| stage(s) >= 10.max(s.seconds / 20))
                    .count()
                    >= 2
            };
            let warning = if repeated(|s| s.recognition) {
                Some("recognition")
            } else if repeated(|s| s.translation) {
                Some("translation")
            } else {
                None
            };
            Some(("usage", warning))
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct History {
    revision: u32,
    hardware: String,
    records: VecDeque<Record>,
    #[serde(skip)]
    pub context: Context,
}

impl History {
    pub fn load(root: &Path, hardware: String, context: Context) -> Self {
        let load = || -> Option<Self> {
            let path = root.join(FILE);
            let info = fs::symlink_metadata(&path).ok()?;
            if !info.is_file() || info.len() > 128_000 {
                return None;
            }
            let mut history: Self =
                serde_json::from_reader(fs::File::open(path).ok()?.take(128_001)).ok()?;
            if history.revision != REVISION
                || history.hardware != hardware
                || history.records.len() > MAX_RECORDS
            {
                return None;
            }
            history.records.retain(Record::valid);
            history.context = context;
            Some(history)
        };
        load().unwrap_or_else(|| Self {
            revision: REVISION,
            hardware,
            records: VecDeque::new(),
            context,
        })
    }

    pub fn clear(&mut self, root: &Path) -> Result<()> {
        match fs::remove_file(root.join(FILE)) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err("성능 기록을 지우지 못했습니다.".into()),
        }
        self.records.clear();
        Ok(())
    }

    pub fn has_records(&self) -> bool {
        !self.records.is_empty()
    }

    fn record(&self, context: Context, id: &str) -> Option<&Record> {
        let key = context.key(catalog::catalog().ok()?, id)?;
        self.records.iter().find(|r| r.key == key)
    }

    fn update(
        &mut self,
        root: &Path,
        context: Context,
        id: &str,
        change: impl FnOnce(&mut Record),
    ) -> Result<()> {
        let key = context
            .key(catalog::catalog()?, id)
            .ok_or("모델 구성을 확인할 수 없습니다.")?;
        let mut record = self
            .records
            .iter()
            .position(|r| r.key == key)
            .and_then(|i| self.records.remove(i))
            .unwrap_or_else(|| Record {
                key,
                ..Record::default()
            });
        change(&mut record);
        self.records.push_front(record);
        self.records.truncate(MAX_RECORDS);
        let bytes = serde_json::to_vec(self).map_err(|_| "성능 기록을 저장하지 못했습니다.")?;
        models::atomic_write(&root.join(FILE), &bytes)
    }

    pub fn add_session(&mut self, root: &Path, id: &str, usage: Usage) -> Result<()> {
        if !usage.valid() {
            return Ok(());
        }
        self.update(root, self.context, id, |record| {
            record.sessions.push_back(usage);
            if record.sessions.len() > MAX_SESSIONS {
                record.sessions.pop_front();
            }
        })
    }

    pub fn evidence(&self, id: &str, sample: &Value) -> (&'static str, Option<&'static str>) {
        if sample["failed"] == true
            || sample["needs_review"] == true
            || sample["content_warning"] == true
        {
            return ("unknown", None);
        }
        if let Some((basis, warning)) = self.record(self.context, id).and_then(Record::usage)
            && (warning.is_some() || !sample.is_null())
        {
            return (basis, warning);
        }
        if sample.is_null() || self.context != self.context.sample() {
            ("estimated", None)
        } else {
            ("sample", None)
        }
    }

    pub fn sample(&self, id: &str) -> Value {
        match self
            .record(self.context.sample(), id)
            .and_then(|r| r.check.as_ref())
        {
            Some(Check::Passed(sample)) => stats(sample),
            Some(Check::Failed) => json!({"failed":true}),
            None => Value::Null,
        }
    }

    pub fn checked(
        &mut self,
        root: &Path,
        id: &str,
        result: Result<Sample>,
        interrupted: bool,
    ) -> Result<Value> {
        if interrupted {
            return Err("작업 중단".into());
        }
        let check = match &result {
            Ok(sample) => Check::Passed(sample.clone()),
            Err(_) => Check::Failed,
        };
        self.update(root, self.context.sample(), id, |r| r.check = Some(check))?;
        result.map(|s| stats(&s))
    }
}

fn stats(sample: &Sample) -> Value {
    let mut value = json!(sample);
    value["limited"] = (sample.needs_review || Device::limited_sample(&value)).into();
    value["scope"] = "single_input".into();
    value
}

/// Only the native app feeds this tracker. Replay, probes and external translators are excluded.
#[derive(Default)]
pub(crate) struct Tracker {
    session: Option<u64>,
    route: Option<(String, Context)>,
}

pub(crate) struct Observation {
    profile: String,
    context: Context,
    usage: Usage,
}

impl Tracker {
    pub fn observe(&mut self, pipeline: &Pipeline, context: Context) -> Option<Observation> {
        if pipeline.phase == Phase::Live {
            let profile = pipeline.chooser.session_profile();
            if self.session != Some(pipeline.session) {
                self.session = Some(pipeline.session);
                self.route = profile.map(|id| (id.to_owned(), context));
            } else if self
                .route
                .as_ref()
                .is_some_and(|(id, scope)| profile != Some(id.as_str()) || context != *scope)
            {
                self.route = None;
            }
        } else if !pipeline.phase.session_active() {
            let session = self.session.take();
            let (profile, context) = self.route.take()?;
            if session == Some(pipeline.session)
                && pipeline.phase == Phase::Stopped
                && !pipeline.stop_timed_out
                && (!context.speaker || pipeline.captions.has_speaker_labels())
            {
                return Some(Observation {
                    profile,
                    context,
                    usage: pipeline.usage(context.inputs)?,
                });
            }
        }
        None
    }
}

impl Observation {
    pub fn save(self) -> Result<()> {
        let root = models::model_root()?;
        let _lock = super::lock_operation(&root)?;
        let mut history = History::load(&root, Device::measure().hardware_key(), self.context);
        history.add_session(&root, &self.profile, self.usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn valid() -> Sample {
        Sample {
            slow: false,
            needs_review: false,
            content_warning: false,
            first_ms: Some(1100),
            request_ms: 950,
            final_request_ms: 100,
            final_asr_ms: 95,
            final_ms: 350,
            source_ms: 900,
            asr_ratio: 0.3,
            warm_ms: 400,
            clips: 2,
            audio_ms: 12080,
        }
    }

    fn setup() -> (tempfile::TempDir, History) {
        let directory = tempdir().unwrap();
        let history = History::load(directory.path(), "test".into(), Context::default());
        (directory, history)
    }

    #[test]
    fn passthrough_uses_auto_checks_but_keeps_its_own_live_history() {
        for (target, recognition, opposite) in [
            (Language::Ko, RecognitionMode::Ko, RecognitionMode::En),
            (Language::En, RecognitionMode::En, RecognitionMode::Ko),
        ] {
            let (folder, mut history) = setup();
            let root = folder.path();
            let fixed = Context {
                target,
                recognition,
                ..Context::default()
            };
            let auto = Context {
                recognition: RecognitionMode::Auto,
                ..fixed
            };
            assert_eq!(fixed.sample(), auto);
            assert_eq!(auto.sample(), auto);
            history.context = fixed;
            let stats = history.checked(root, "light", Ok(valid()), false).unwrap();
            assert_eq!(history.evidence("light", &stats), ("estimated", None));
            let usage = Usage {
                seconds: 600,
                recognition: 40,
                translation: 0,
            };
            for _ in 0..3 {
                history.add_session(root, "light", usage).unwrap();
            }
            assert_eq!(
                history.evidence("light", &stats),
                ("usage", Some("recognition"))
            );
            history.context = auto;
            assert_eq!(history.sample("light"), stats);
            assert_eq!(history.evidence("light", &stats), ("sample", None));
            history.context.recognition = opposite;
            assert_eq!(history.context.sample(), history.context);
            assert!(history.sample("light").is_null());
        }
    }

    #[test]
    fn hardware_pins_revision_and_direction_bound_the_cache() {
        let (folder, mut history) = setup();
        let root = folder.path();
        history.checked(root, "light", Ok(valid()), false).unwrap();
        let context = history.context;
        let mut other = Context {
            recognition: RecognitionMode::Auto,
            ..context
        };
        for route in [
            other,
            Context {
                target: Language::En,
                ..other
            },
        ] {
            let fresh = History::load(root, "test".into(), route);
            assert!(fresh.sample("light").is_null());
        }
        other = Context {
            inputs: 2,
            speaker: true,
            ..context
        };
        assert_eq!(
            History::load(root, "test".into(), other).sample("light")["scope"],
            "single_input"
        );
        assert!(!History::load(root, "another".into(), context).has_records());
        for portable in [false, true] {
            let mut data = catalog::test_catalog(portable);
            let old = context.key(&data, "light");
            assert!(old.is_some());
            let speaker_key = other.key(&data, "light");
            data["components"]["speaker"]["files"][0]["sha256"] = json!("changed");
            assert_ne!(speaker_key, other.key(&data, "light"));
            assert_eq!(old, context.key(&data, "light"));
            data["components"]["hy18q4"]["files"][0]["sha256"] = json!("changed");
            assert_ne!(old, context.key(&data, "light"));
        }
        history.revision -= 1;
        fs::write(root.join(FILE), serde_json::to_vec(&history).unwrap()).unwrap();
        assert!(!History::load(root, "test".into(), context).has_records());
    }

    #[test]
    fn a_final_request_cannot_follow_its_response() {
        let mut sample = valid();
        sample.final_request_ms = sample.final_ms + 1;
        assert!(!sample.valid());
    }

    #[test]
    fn failures_override_success_without_changing_selection_and_cancellation_does_nothing() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let path = root.join("selection.json");
        let original = br#"{"active":{"id":"balanced"},"previous":{"id":"light"}}"#;
        fs::write(&path, original).unwrap();
        history.checked(root, "light", Ok(valid()), false).unwrap();
        let bytes = fs::read(root.join(FILE)).unwrap();
        assert!(
            history
                .checked(root, "light", Err("cancel".into()), true)
                .is_err()
        );
        assert_eq!(bytes, fs::read(root.join(FILE)).unwrap());
        assert!(
            history
                .checked(root, "light", Err("runtime".into()), false)
                .is_err()
        );
        history = History::load(root, "test".into(), history.context);
        assert_eq!(history.sample("light"), json!({"failed":true}));
        let replacement = Sample {
            asr_ratio: 0.8,
            ..valid()
        };
        assert_eq!(
            history
                .checked(root, "light", Ok(replacement), false)
                .unwrap()["limited"],
            true
        );
        assert_eq!(
            history.checked(root, "light", Ok(valid()), false).unwrap()["limited"],
            false
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        history.clear(root).unwrap();
        assert!(!root.join(FILE).exists());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn real_usage_requires_duration_repeat_and_the_same_workload() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let id = "accurate";
        let sample = history.checked(root, id, Ok(valid()), false).unwrap();
        let good = Usage {
            seconds: 600,
            ..Usage::default()
        };
        let late = Usage {
            translation: 45,
            ..good
        };
        for usage in [good, late] {
            history.add_session(root, id, usage).unwrap();
            assert_eq!(history.evidence(id, &sample), ("sample", None));
        }
        history.add_session(root, id, late).unwrap();
        assert_eq!(
            history.evidence(id, &sample),
            ("usage", Some("translation"))
        );
        history.context.inputs = 2;
        assert_eq!(history.evidence(id, &sample), ("estimated", None));
        history.context.inputs = 1;
        history.context.speaker = true;
        assert_eq!(history.evidence(id, &sample), ("estimated", None));
        history.context.speaker = false;
        for _ in 0..2 {
            history.add_session(root, id, good).unwrap();
        }
        assert_eq!(history.evidence(id, &sample), ("usage", None));
        assert_eq!(history.evidence(id, &Value::Null), ("estimated", None));
        for _ in 0..8 {
            history
                .add_session(
                    root,
                    id,
                    Usage {
                        recognition: 45,
                        ..good
                    },
                )
                .unwrap();
        }
        assert_eq!(
            history.evidence(id, &sample),
            ("usage", Some("recognition"))
        );
        assert_eq!(history.records[0].sessions.len(), MAX_SESSIONS);
        assert!(
            !String::from_utf8(fs::read(root.join(FILE)).unwrap())
                .unwrap()
                .contains(id)
        );
    }

    #[test]
    fn empty_or_corrupt_cache_cannot_hide_or_select_models() {
        let (folder, history) = setup();
        for data in [b"null".to_vec(), b"{".to_vec(), vec![b' '; 128001]] {
            fs::write(folder.path().join(FILE), data).unwrap();
            let loaded = History::load(folder.path(), "test".into(), history.context);
            assert!(!loaded.has_records());
            assert!(loaded.sample("accurate").is_null());
        }
        assert!(!folder.path().join("selection.json").exists());
    }
}
