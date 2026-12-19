//! Run the built offline tool in a fresh tree with synthetic, non-account data.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const NAMES: [&str; 3] = ["baseline", "codex", "claude"];

struct Trial {
    root: TempDir,
    local: Vec<Value>,
    blind: Vec<Value>,
    keys: Vec<Value>,
    scores: Vec<Value>,
}

impl Trial {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        fs::create_dir_all(folder.join("tests/fixtures")).unwrap();
        fs::create_dir_all(folder.join(".local/v012")).unwrap();
        let corpus = (0..80)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(folder.join("tests/fixtures/translation-trial.txt"), corpus).unwrap();
        for provider in &NAMES[1..] {
            let slots = folder.join(".local/cli-trial").join(provider);
            fs::create_dir_all(&slots).unwrap();
            for slot in 0..100 {
                let result = match slot {
                    0..5 => json!({"Err":"failed"}),
                    5..90 => json!({"Ok":format!("{provider}{}",slot-10)}),
                    _ => {
                        json!({"Ok":json!({"translations":vec!["문장";8],"summary":"내용"}).to_string()})
                    }
                };
                let row = json!({"slot":slot,"provider":provider,"model":"test","ms":slot,"result":result,"review":null});
                fs::write(slots.join(format!("{slot:02}.json")), row.to_string()).unwrap();
            }
        }
        let local = (0..80)
            .map(|i| {
                json!({
                    "start_ms":i*5000,"translation_ms":i,"korean":format!("baseline{i}"),
                    "input":{"selected_context_turns":2},"review":null,"error":null
                })
            })
            .collect();
        let (mut blind, mut keys, mut scores) = (Vec::new(), Vec::new(), Vec::new());
        for i in (10..70).step_by(4).chain(69..80) {
            let mut key = json!({});
            let mut row = json!({"id":i,"english":i.to_string()});
            let mut score = json!({"id":i});
            for (j, letter) in ["A", "B", "C"].iter().enumerate() {
                let source = (i + j) % 3;
                key[*letter] = json!(NAMES[source]);
                row[*letter] = json!(format!("{}{i}", NAMES[source]));
                score[*letter] = json!(source);
            }
            blind.push(row);
            keys.push(key);
            scores.push(score);
        }
        Self {
            root,
            local,
            blind,
            keys,
            scores,
        }
    }

    fn change_slot(&self, slot: u32, change: impl FnOnce(&mut Value)) {
        let file = self
            .root
            .path()
            .join(format!(".local/cli-trial/codex/{slot:02}.json"));
        let mut row = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        change(&mut row);
        fs::write(file, row.to_string()).unwrap();
    }

    fn run(&self) -> Output {
        let folder = self.root.path().join(".local/v012");
        fs::write(
            folder.join("local.jsonl"),
            self.local
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        for (file, data) in [
            ("blind.json", &self.blind),
            ("blind-scores.json", &self.scores),
            ("decode.json", &self.keys),
        ] {
            fs::write(folder.join(file), serde_json::to_vec(data).unwrap()).unwrap();
        }
        Command::new(env!("CARGO_BIN_EXE_cue-translation-trial"))
            .env_clear()
            .current_dir(self.root.path())
            .arg("--root")
            .arg(self.root.path())
            .output()
            .unwrap()
    }

    fn report(&self) -> Value {
        let result = self.run();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(result.stderr.is_empty());
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn rejected(&self, reason: &str) {
        let result = self.run();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains("SENSITIVE"));
    }
}

#[test]
fn fixed_slots_and_per_sentence_blinding() {
    let trial = Trial::new();
    let result = trial.report();
    assert_eq!(result["matched"]["baseline"]["median_ms"], 39.5);
    assert_eq!(result["local"]["matched_context_turns"], json!({"2":60}));
    assert_eq!(
        result["local"]["successful"],
        json!({"n":80,"median_ms":39.5,"p95_ms":75})
    );
    for provider in &NAMES[1..] {
        let counts = &result["cli"][*provider];
        assert_eq!(counts["attempts"], 100);
        assert_eq!(counts["ok"], 95);
        assert_eq!(counts["errors"], 5);
        assert_eq!(counts["valid_batch_shapes"], 10);
        assert_eq!(
            counts["phases"]["probe"]["successful"],
            json!({"n":5,"median_ms":7,"p95_ms":9})
        );
        assert_eq!(
            result["matched"][*provider],
            json!({"n":60,"median_ms":49.5,"p95_ms":76,"skipped_at_5s":0})
        );
    }
    assert_eq!(result["blind"]["n"], 26);
    assert_eq!(result["blind"]["scores"]["claude"]["total"], 52);
    assert_eq!(result["blind"]["scores"]["codex"]["checks"], 10);
    assert_eq!(result["blind"]["scores"]["baseline"]["total"], 0);
}

#[test]
fn incomplete_or_misaligned_inputs_fail_without_disclosing_text() {
    let mut trial = Trial::new();
    trial.blind[0]["A"] = json!("SENSITIVE unrelated translation");
    trial.rejected("Invalid blind");
    trial.local[1]["start_ms"] = json!(0);
    trial.rejected("fixture order");
    let trial = Trial::new();
    trial.change_slot(0, |r| *r = json!({}));
    trial.rejected("mismatched slot");
}

#[test]
fn only_successful_single_slots_need_review_and_all_files_are_required() {
    let trial = Trial::new();
    let remove_review = |row: &mut Value| {
        row.as_object_mut().unwrap().remove("review");
    };
    trial.change_slot(0, remove_review);
    trial.change_slot(91, remove_review);
    assert_eq!(trial.report()["cli"]["codex"]["single_review_flags"], 0);
    trial.change_slot(16, remove_review);
    trial.rejected("mismatched slot");
    trial.change_slot(16, |r| r["review"] = Value::Null);
    fs::remove_file(trial.root.path().join(".local/cli-trial/claude/99.json")).unwrap();
    trial.rejected("Cannot read claude/99.json");
}

#[test]
fn unsuccessful_or_extra_local_rows_are_rejected() {
    let mut trial = Trial::new();
    trial.local[0]["error"] = json!("SENSITIVE");
    trial.rejected("fixture order");
    trial.local[0]["error"] = Value::Null;
    trial.local[0]["translation_ms"] = json!(true);
    trial.rejected("Invalid local row");
    trial.local[0]["translation_ms"] = json!(0);
    trial.local.push(trial.local[79].clone());
    trial.rejected("fixture order");
}

#[test]
fn durations_model_and_result_shapes_are_validated() {
    let trial = Trial::new();
    trial.change_slot(22, |r| r["model"] = json!("SENSITIVE"));
    trial.rejected("Mixed models");
    trial.change_slot(22, |r| r["model"] = json!("test"));
    trial.change_slot(38, |r| r["result"] = json!({"Err":"SENSITIVE"}));
    trial.rejected("Missing comparison output");
    trial.change_slot(38, |r| r["result"]["Ok"] = json!("SENSITIVE"));
    trial.rejected("mismatched slot");
    for invalid in [json!(true), json!(-1), json!(1.2)] {
        trial.change_slot(38, |r| {
            r["result"] = json!({"Ok":"codex28"});
            r["ms"] = invalid;
        });
        trial.rejected("mismatched slot");
    }
}

#[test]
fn blind_scores_are_bounded_and_keys_are_permutations() {
    let mut trial = Trial::new();
    trial.scores[0]["A"] = json!(true);
    trial.rejected("Invalid blind");
    trial.scores[0]["A"] = json!(3);
    trial.rejected("Invalid blind");
    trial.scores[0]["A"] = json!(1);
    trial.keys[0]["B"] = trial.keys[0]["A"].clone();
    trial.rejected("alignment mismatch");
    trial.keys.pop();
    trial.rejected("Expected 26 rows");
}

#[test]
fn empty_success_phase_ties_and_review_flags_are_counted() {
    let mut trial = Trial::new();
    for slot in 5..10 {
        trial.change_slot(slot, |r| r["result"] = json!({"Err":"SENSITIVE"}));
    }
    trial.change_slot(15, |r| r["review"] = json!("SENSITIVE"));
    trial.local[16]["input"]["selected_context_turns"] = Value::Null;
    trial.local[17]["review"] = json!("SENSITIVE");
    trial.scores[0] = json!({"id":10,"A":1,"B":1,"C":1});
    let result = trial.report();
    assert_eq!(
        result["cli"]["codex"]["phases"]["probe"]["successful"],
        json!({"n":0})
    );
    assert_eq!(result["cli"]["codex"]["single_review_flags"], 1);
    assert_eq!(result["local"]["review_flags"], 1);
    assert_eq!(
        result["local"]["matched_context_turns"],
        json!({"2":59,"null":1})
    );
    assert_eq!(result["blind"]["three_way_ties"], 1);
    assert!(!result.to_string().contains("SENSITIVE"));
}
