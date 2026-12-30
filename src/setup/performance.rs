//! Device-local evidence. Never store transcripts, audio, file paths or meeting IDs here.
use super::{
    Result,
    benchmark::{FINGERPRINT, Failure, Sample},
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
const MAX_BYTES: usize = 128_000;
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
        // Window scheduling and final retries can change both timing and content.
        if let Some(version) = catalog::preview_version(catalog, pair[0]) {
            version.hash(&mut hash);
        }
        for key in pair.into_iter().chain(self.speaker.then_some("speaker")) {
            key.hash(&mut hash);
            for file in catalog["components"][key]["files"].as_array()? {
                (file["path"].as_str()?, file["sha256"].as_str()?).hash(&mut hash);
            }
        }
        Some(hash.finish())
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Check {
    Passed(Sample),
    Failed,
}

// Clearing timings must not make a rejected pair usable. Preserve only
// the reason to retest, scoped to the same model files and language route.
#[derive(Clone, Serialize, Deserialize)]
enum Retest {
    Failed,
    NeedsReview,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Record {
    key: u64,
    check: Option<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retest: Option<Retest>,
    // Keep the original "Failed" representation readable by older apps.
    #[serde(flatten)]
    failure: Option<Failure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<String>,
    sessions: VecDeque<Usage>,
}

impl Record {
    fn has_statistics(&self) -> bool {
        self.check.is_some() || !self.sessions.is_empty()
    }

    fn clear_statistics(&mut self) -> bool {
        if let Some(check) = self.check.take() {
            self.retest = match check {
                Check::Passed(sample) => sample.needs_review.then_some(Retest::NeedsReview),
                Check::Failed => Some(Retest::Failed),
            };
        }
        self.failure = None;
        self.sessions.clear();
        self.retest.is_some()
    }

    fn sample(&self) -> Value {
        match &self.check {
            Some(Check::Passed(sample)) => stats(sample),
            Some(Check::Failed) => {
                let mut sample = json!({"failed":true});
                if let Some(failure) = self.failure {
                    failure.annotate(&mut sample);
                }
                sample
            }
            None => match self.retest {
                Some(Retest::NeedsReview) => json!({"needs_review":true}),
                Some(Retest::Failed) => json!({"failed":true}),
                None => Value::Null,
            },
        }
    }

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
                    .filter(|s| stage(s) >= 10.max(s.seconds.div_ceil(20)))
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

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct History {
    revision: u32,
    hardware: String,
    records: VecDeque<Record>,
    #[serde(skip)]
    pub context: Context,
    #[serde(skip)]
    pub(super) stamp: u64,
}

impl History {
    // A quick switch only checks the small, atomic history file. No model
    // hashing or system performance probe runs on the UI thread.
    fn bytes(root: &Path) -> Option<Vec<u8>> {
        let path = root.join(FILE);
        let info = fs::symlink_metadata(&path).ok()?;
        if !info.is_file() || info.len() > MAX_BYTES as u64 {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() <= MAX_BYTES).then_some(bytes)
    }

    fn stamp(bytes: &[u8]) -> u64 {
        let mut hash = DefaultHasher::new();
        bytes.hash(&mut hash);
        hash.finish()
    }

    pub(super) fn current_stamp(root: &Path) -> u64 {
        Self::bytes(root).as_deref().map_or(0, Self::stamp)
    }

    pub fn load(root: &Path, hardware: String, context: Context) -> Self {
        let bytes = Self::bytes(root);
        let stamp = bytes.as_deref().map_or(0, Self::stamp);
        if let Some(mut history) = bytes
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Self>(b).ok())
            && history.revision == REVISION
            && history.hardware == hardware
            && history
                .records
                .iter()
                .filter(|r| r.has_statistics())
                .count()
                <= MAX_RECORDS
        {
            history.records.retain(Record::valid);
            history.context = context;
            history.stamp = stamp;
            return history;
        }
        Self {
            revision: REVISION,
            hardware,
            records: VecDeque::new(),
            context,
            stamp,
        }
    }

    pub fn clear(&mut self, root: &Path) -> Result<()> {
        let mut next = self.clone();
        next.records.retain_mut(Record::clear_statistics);
        self.commit(root, next)
    }

    pub fn has_records(&self) -> bool {
        self.records.iter().any(Record::has_statistics)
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
        let mut next = self.clone();
        let records = &mut next.records;
        let mut record = records
            .iter()
            .position(|r| r.key == key)
            .and_then(|i| records.remove(i))
            .unwrap_or_else(|| Record {
                key,
                ..Record::default()
            });
        change(&mut record);
        records.push_front(record);
        if records.len() > MAX_RECORDS {
            let mut retained = 0;
            records.retain_mut(|r| {
                retained += usize::from(r.has_statistics());
                retained <= MAX_RECORDS || r.clear_statistics()
            });
        }
        self.commit(root, next)
    }

    // Setup can still publish an inventory after a write fails. Keep its
    // measurements and quick-switch stamp on the same committed revision.
    fn commit(&mut self, root: &Path, mut next: Self) -> Result<()> {
        next.stamp = if next.records.is_empty() {
            match fs::remove_file(root.join(FILE)) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("성능 기록을 지우지 못했습니다.".into()),
            }
            0
        } else {
            let bytes =
                serde_json::to_vec(&next).map_err(|_| "성능 기록을 저장하지 못했습니다.")?;
            if bytes.len() > MAX_BYTES {
                return Err("성능 기록을 저장하지 못했습니다.".into());
            }
            models::atomic_write(&root.join(FILE), &bytes)
                .map_err(|_| "성능 기록을 저장하지 못했습니다.")?;
            Self::stamp(&bytes)
        };
        *self = next;
        Ok(())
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
        let usage = self.record(self.context, id).and_then(Record::usage);
        if sample["failed"] == true
            || sample["needs_review"] == true
            || sample["content_warning"] == true
        {
            return ("unknown", usage.and_then(|(_, warning)| warning));
        }
        if let Some((basis, warning)) = usage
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

    #[cfg(test)]
    pub fn sample(&self, id: &str) -> Value {
        self.record(self.context.sample(), id)
            .map_or(Value::Null, Record::sample)
    }

    // Reinstalling either file invalidates the pass, including a download-only
    // replacement. Keep past warnings visible until a fresh run supersedes them.
    pub fn installed_sample(&self, id: &str, paths: &Value) -> Value {
        let Some(record) = self.record(self.context.sample(), id) else {
            return Value::Null;
        };
        let mut sample = record.sample();
        if record
            .files
            .as_deref()
            .is_some_and(|files| paths["revision"] == files)
        {
            return sample;
        }
        if sample["failed"] == true
            || sample["needs_review"] == true
            || sample["content_warning"] == true
            || Device::limited_sample(&sample)
        {
            sample["expired"] = true.into();
            return sample;
        }
        Value::Null
    }

    // Return the same measurement that a later scan will see, including a
    // recorded failure. An interruption or write error is not a measurement.
    pub fn checked(
        &mut self,
        root: &Path,
        id: &str,
        files: &str,
        result: std::result::Result<Sample, Failure>,
        interrupted: bool,
    ) -> Result<Value> {
        if interrupted {
            return Err("작업 중단".into());
        }
        self.update(root, self.context.sample(), id, |r| {
            r.files = Some(files.into());
            r.retest = None;
            r.failure = result.as_ref().err().copied();
            r.check = Some(result.map_or(Check::Failed, Check::Passed));
        })?;
        Ok(self.records[0].sample())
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
            content_issue: None,
            first_ms: Some(1100),
            request_ms: 950,
            final_request_ms: 100,
            final_asr_ms: 95,
            peak_final_asr_ms: None,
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
    fn a_failed_write_keeps_the_last_committed_check_and_stamp() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let id = "light";
        let rejected = history
            .checked(root, id, "v1", Err(Failure::NO_TRANSCRIPT), false)
            .unwrap();
        let stamp = History::current_stamp(root);
        // A directory at the destination blocks both atomic replacement and deletion.
        let blocked = tempdir().unwrap();
        fs::create_dir(blocked.path().join(FILE)).unwrap();
        let blocked = blocked.path();
        assert!(
            history
                .checked(blocked, id, "v1", Ok(valid()), false)
                .is_err()
        );
        assert_eq!(
            history.installed_sample(id, &json!({"revision":"v1"})),
            rejected
        );
        let usage = Usage {
            seconds: 600,
            ..Default::default()
        };
        assert!(history.add_session(blocked, id, usage).is_err());
        assert!(history.clear(blocked).is_err());
        assert_eq!(history.stamp, stamp);
        assert_eq!(
            json!(history),
            json!(History::load(root, "test".into(), history.context))
        );

        let passed = history.checked(root, id, "v1", Ok(valid()), false).unwrap();
        assert!(history.clear(blocked).is_err());
        assert_eq!(history.sample(id), passed);
        assert_eq!(history.stamp, History::current_stamp(root));
    }

    #[test]
    fn clearing_timings_preserves_rejected_checks_until_the_same_route_passes() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let context = history.context;
        let review = Sample {
            needs_review: true,
            ..valid()
        };
        for (id, result) in [
            ("light", Err(Failure::NO_TRANSCRIPT)),
            ("balanced", Ok(review)),
            ("accurate", Ok(valid())),
        ] {
            history.checked(root, id, "v1", result, false).unwrap();
            history
                .add_session(
                    root,
                    id,
                    Usage {
                        seconds: 700,
                        recognition: 20,
                        translation: 12,
                    },
                )
                .unwrap();
        }
        assert!(history.has_records());
        for _ in 0..2 {
            history.clear(root).unwrap();
            history = History::load(root, "test".into(), context);
            assert!(!history.has_records());
            assert_eq!(history.sample("light"), json!({"failed": true}));
            assert_eq!(history.sample("balanced"), json!({"needs_review": true}));
            assert!(history.sample("accurate").is_null());
            assert!(
                history
                    .records
                    .iter()
                    .all(|r| r.check.is_none() && r.failure.is_none() && r.sessions.is_empty())
            );
        }
        history.context.recognition = RecognitionMode::Auto;
        assert!(history.sample("light").is_null());
        history
            .checked(root, "light", "v1", Ok(valid()), false)
            .unwrap();
        history.context = context;
        for (id, flag) in [("light", "failed"), ("balanced", "needs_review")] {
            let paths = json!({"revision": "v1"});
            assert_eq!(history.installed_sample(id, &paths)[flag], true);
            assert!(history.checked(root, id, "v1", Ok(valid()), true).is_err());
            assert_eq!(history.sample(id)[flag], true);
            history.checked(root, id, "v1", Ok(valid()), false).unwrap();
            history = History::load(root, "test".into(), context);
            assert!(crate::device::complete_sample(
                &history.installed_sample(id, &paths)
            ));
        }
        history.clear(root).unwrap();
        assert!(!root.join(FILE).exists());
    }

    #[test]
    fn expiring_old_measurements_cannot_remove_a_required_retest() {
        let (folder, mut history) = setup();
        let root = folder.path();
        history
            .checked(root, "light", "v1", Err(Failure::NO_TRANSCRIPT), false)
            .unwrap();
        history.clear(root).unwrap();
        let review = Sample {
            needs_review: true,
            ..valid()
        };
        history
            .checked(root, "balanced", "v2", Ok(review), false)
            .unwrap();
        for key in 0..MAX_RECORDS as u64 {
            history.records.push_front(Record {
                key,
                check: Some(Check::Passed(valid())),
                ..Record::default()
            });
        }
        history
            .checked(root, "accurate", "v3", Ok(valid()), false)
            .unwrap();
        let history = History::load(root, "test".into(), history.context);
        assert_eq!(history.records.len(), MAX_RECORDS + 2);
        assert_eq!(history.sample("light"), json!({"failed":true}));
        assert_eq!(history.sample("balanced"), json!({"needs_review":true}));
        assert_eq!(history.sample("accurate")["first_ms"], 1100);
        assert!(!history.records.iter().any(|r| r.key == 0));
    }

    #[test]
    fn stale_checks_are_invalid_after_another_window_retests_or_clears_history() {
        let (folder, mut first) = setup();
        let root = folder.path();
        let guard = |stamp: u64| {
            let manager = super::super::Manager {
                checks: json!({"history": stamp}),
                ..Default::default()
            };
            manager.check_history(root)
        };
        assert!(guard(first.stamp).is_ok());
        let original = first.stamp;
        first
            .checked(root, "light", "file", Ok(valid()), false)
            .unwrap();
        assert!(guard(original).is_err());
        let mut other = History::load(root, "test".into(), Context::default());
        assert_eq!(first.stamp, other.stamp);
        assert!(guard(first.stamp).is_ok());
        let mut slow = valid();
        slow.final_ms = 1800;
        other
            .checked(root, "light", "file", Ok(slow), false)
            .unwrap();
        assert!(guard(first.stamp).is_err());
        assert!(guard(other.stamp).is_ok());
        let updated = other.stamp;
        other.clear(root).unwrap();
        assert!(guard(updated).is_err());
        assert!(guard(other.stamp).is_ok());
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
            let stats = history
                .checked(root, "light", "v1", Ok(valid()), false)
                .unwrap();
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
    fn a_content_warning_cannot_lower_retest_memory_for_another_workload() {
        let (folder, mut history) = setup();
        let device = Device::from_cpu_probe(
            br#"{"cpu":"Intel","cores":8,"total":17179869184,"available":13958643712,"load":0.2}"#,
        );
        let id = "accurate";
        for content_warning in [false, true] {
            history
                .checked(
                    folder.path(),
                    id,
                    "v1",
                    Ok(Sample {
                        content_warning,
                        ..valid()
                    }),
                    false,
                )
                .unwrap();
            for context in [
                Context {
                    inputs: 2,
                    ..Context::default()
                },
                Context {
                    speaker: true,
                    ..Context::default()
                },
            ] {
                history.context = context;
                let mut sample = history.installed_sample(id, &json!({"revision": "v1"}));
                assert_eq!(sample["content_warning"], content_warning);
                assert!(!super::super::tested_before(
                    &history,
                    "benchmark",
                    id,
                    &sample
                ));
                sample["evidence"] = history.evidence(id, &sample).0.into();
                sample["installed"] = true.into();
                sample["id"] = id.into();
                device.assess_profile(&mut sample);
                assert_eq!(sample["memory_bytes"], 15u64 << 30);
                assert_eq!(sample["test_deferred"], true);
                if content_warning {
                    assert_eq!(sample["suitability"], "content_warning");
                }
            }
        }
    }

    #[test]
    fn a_previous_pass_cannot_authorize_a_replacement_above_the_initial_ram_limit() {
        let (folder, mut history) = setup();
        let device =
            Device::from_cpu_probe(br#"{"total":8589934592,"available":4294967296,"cores":4}"#);
        let id = "balanced";
        history
            .checked(folder.path(), id, "before", Ok(valid()), false)
            .unwrap();
        let ready = |action, revision| {
            super::super::has_test_memory(&device, &history, action, id, || {
                Ok(json!({"paths":{id:{"revision":revision}}}))
            })
            .unwrap()
        };
        for action in ["activate", "benchmark"] {
            assert!(ready(action, "before"));
            assert!(!ready(action, "after"));
        }
        for action in ["install", "trial"] {
            assert!(!ready(action, "before"));
        }
    }

    #[test]
    fn reinstalled_files_keep_warnings_but_require_their_own_check() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let files = |revision| json!({"revision":revision});
        let id = "wsmall_hy18q4";
        let passed = history
            .checked(root, id, "first", Ok(valid()), false)
            .unwrap();
        let mut history = History::load(root, "test".into(), Context::default());
        assert_eq!(history.installed_sample(id, &files("first")), passed);
        assert!(history.installed_sample(id, &files("second")).is_null());
        assert!(history.installed_sample(id, &Value::Null).is_null());

        for sample in [
            Sample {
                slow: true,
                ..valid()
            },
            Sample {
                asr_ratio: 0.81,
                ..valid()
            },
            Sample {
                needs_review: true,
                ..valid()
            },
        ] {
            history
                .checked(root, id, "first", Ok(sample), false)
                .unwrap();
            assert_eq!(history.installed_sample(id, &Value::Null)["expired"], true);
        }
        history
            .checked(root, id, "first", Err(Failure::NO_TRANSCRIPT), false)
            .unwrap();
        assert_eq!(
            history.installed_sample(id, &Value::Null),
            json!({"failed":true,"expired":true,"failure_stage":"recognition_inference","failure_code":"no_transcript"})
        );

        let bad = Sample {
            content_warning: true,
            ..valid()
        };
        history.checked(root, id, "second", Ok(bad), false).unwrap();
        let expired = history.installed_sample(id, &files("third"));
        assert_eq!(expired["content_warning"], true);
        assert_eq!(expired["expired"], true);
        assert!(!super::super::reusable_sample("activate", &expired));
        let refreshed = history
            .checked(root, id, "third", Ok(valid()), false)
            .unwrap();
        assert!(super::super::reusable_sample("activate", &refreshed));
        assert_eq!(history.installed_sample(id, &files("third")), refreshed);
    }

    #[test]
    fn hardware_pins_revision_and_direction_bound_the_cache() {
        let (folder, mut history) = setup();
        let root = folder.path();
        history
            .checked(root, "light", "v1", Ok(valid()), false)
            .unwrap();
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
    fn accepting_a_speed_warning_survives_a_history_reload() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let context = Context::default();
        let id = "turboq5_hy18q4";
        let mut history = History::load(root, "pc".into(), context);
        let token =
            |stats: &Value| crate::setup::warning_token(context, id, "files", stats, None).unwrap();
        // Timings come from a ratio of durations, not a rounded display value.
        for n in 0..16 {
            let sample = Sample {
                asr_ratio: f64::from_bits(0.4342925358443708_f64.to_bits() - 8 + n),
                first_ms: Some(6008),
                slow: true,
                ..valid()
            };
            let saved = history
                .checked(root, id, "files", Ok(sample), false)
                .unwrap();
            let loaded = History::load(root, "pc".into(), context)
                .installed_sample(id, &json!({"revision":"files"}));
            assert_eq!(
                token(&saved),
                token(&loaded),
                "{} / {}",
                saved["asr_ratio"],
                loaded["asr_ratio"]
            );
        }
    }

    #[test]
    fn a_final_request_cannot_follow_its_response() {
        let mut sample = valid();
        sample.peak_final_asr_ms = Some(sample.final_ms + 1);
        assert!(!sample.valid());
        sample.peak_final_asr_ms = Some(sample.final_asr_ms - 1);
        assert!(!sample.valid());
        sample.peak_final_asr_ms = Some(sample.final_asr_ms);
        assert!(sample.valid());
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
        history
            .checked(root, "light", "v1", Ok(valid()), false)
            .unwrap();
        let bytes = fs::read(root.join(FILE)).unwrap();
        assert!(
            history
                .checked(root, "light", "v1", Err(Failure::NO_TRANSCRIPT), true)
                .is_err()
        );
        assert_eq!(bytes, fs::read(root.join(FILE)).unwrap());
        let issue = Failure::runtime(&Ok((false, true))).unwrap();
        let failed = history
            .checked(root, "light", "v1", Err(issue), false)
            .unwrap();
        history = History::load(root, "test".into(), history.context);
        assert_eq!(
            failed,
            json!({"failed":true,"failure_stage":"runtime_startup","failure_code":"translation_unavailable"})
        );
        assert_eq!(history.sample("light"), failed);
        let replacement = Sample {
            asr_ratio: 0.8,
            ..valid()
        };
        assert_eq!(
            history
                .checked(root, "light", "v1", Ok(replacement), false)
                .unwrap()["limited"],
            true
        );
        assert_eq!(
            history
                .checked(root, "light", "v1", Ok(valid()), false)
                .unwrap()["limited"],
            false
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        history.clear(root).unwrap();
        assert!(!root.join(FILE).exists());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn legacy_failures_survive_and_untrusted_labels_do_not_reach_reports() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let id = "light";
        history
            .checked(root, id, "v1", Err(Failure::NO_TRANSCRIPT), false)
            .unwrap();
        let mut data = json!(history);
        let record = data["records"][0].as_object_mut().unwrap();
        assert_eq!(record["check"], "Failed");
        record.remove("failure_stage");
        record.remove("failure_code");
        let load = |data: &Value| {
            fs::write(root.join(FILE), data.to_string()).unwrap();
            History::load(root, "test".into(), Context::default())
        };
        assert_eq!(load(&data).sample(id), json!({"failed":true}));
        data["records"][0]["failure_stage"] = "private/transcript".into();
        data["records"][0]["failure_code"] = "secret".into();
        let mut history = load(&data);
        assert_eq!(
            history.sample(id),
            json!({"failed":true,"failure_stage":"unknown","failure_code":"unknown"})
        );
        history.checked(root, id, "v1", Ok(valid()), false).unwrap();
        assert!(history.sample(id).get("failure_code").is_none());
        assert!(json!(history)["records"][0].get("failure_stage").is_none());
    }

    #[test]
    fn lag_requires_five_percent_and_survives_a_content_warning() {
        let (folder, mut history) = setup();
        let id = "wsmall_hy18q4";
        let sample = json!({"content_warning": true, "content_issue": "translation"});
        for lag in [30, 31] {
            let usage = Usage {
                seconds: 601,
                recognition: lag,
                translation: 0,
            };
            for _ in 0..3 {
                history.add_session(folder.path(), id, usage).unwrap();
            }
            let expected = (lag == 31).then_some("recognition");
            assert_eq!(history.evidence(id, &sample), ("unknown", expected));
        }
    }

    #[test]
    fn real_usage_requires_duration_repeat_and_the_same_workload() {
        let (folder, mut history) = setup();
        let root = folder.path();
        let id = "accurate";
        let sample = history.checked(root, id, "v1", Ok(valid()), false).unwrap();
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
