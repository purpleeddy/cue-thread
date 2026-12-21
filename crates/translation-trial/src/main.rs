//! Summarize saved synthetic translation results. No provider, model, network,
//! or credential access. Keep prompts and translations out of all diagnostics.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::ExitCode};

const SOURCES: [&str; 3] = ["baseline", "codex", "claude"];
// Slots 0..10 repeat the first ten sentences. Each slot from 90 translates
// eight sentences. The producer is src/tests/cli_trial.rs.
const PHASES: [(&str, std::ops::Range<usize>); 5] = [
    ("probe", 0..10),
    ("first_ten", 10..20),
    ("matched", 20..80),
    ("checks", 80..90),
    ("batch", 90..100),
];

#[derive(Deserialize)]
struct Slot {
    slot: usize,
    provider: String,
    model: String,
    ms: u64,
    result: Result<String, String>,
    #[serde(default, deserialize_with = "review_flag")]
    review: Option<bool>,
}

// Only successful single-sentence slots require a review field. Explicit
// null means "no flag", while an absent field indicates an incomplete row.
fn review_flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Value::deserialize(d).map(|value| Some(!value.is_null()))
}

#[derive(Deserialize)]
struct Local {
    start_ms: u64,
    translation_ms: u64,
    korean: String,
    #[serde(default)]
    input: Value,
    review: Value,
    error: Value,
}

fn timings(ms: &[u64]) -> Result<Value, String> {
    if ms.is_empty() {
        return Err("Expected nonnegative integer durations".into());
    }
    let mut sorted = ms.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = if n.is_multiple_of(2) {
        let pair = u128::from(sorted[n / 2 - 1]) + u128::from(sorted[n / 2]);
        json!(pair as f64 / 2.)
    } else {
        json!(sorted[n / 2])
    };
    Ok(json!({"n":n, "median_ms":median, "p95_ms":sorted[(95*n-1)/100]}))
}

// No queue. An arrival exactly at completion starts the next request.
fn skipped(ms: &[u64]) -> usize {
    let mut busy_until = 0;
    let mut skipped = 0;
    for (i, &duration) in ms.iter().enumerate() {
        let arrival = i as u128 * 5000;
        if arrival < busy_until {
            skipped += 1;
        } else {
            busy_until = arrival + duration as u128;
        }
    }
    skipped
}

fn valid_batch(text: &str) -> bool {
    let Ok(batch) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let present = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    batch["translations"]
        .as_array()
        .is_some_and(|lines| lines.len() == 8 && lines.iter().all(present))
        && present(&batch["summary"])
}

fn read(folder: &Path, name: &str) -> Result<String, String> {
    fs::read_to_string(folder.join(name)).map_err(|e| format!("Cannot read {name}: {e}"))
}

fn read_cli(folder: &Path, provider: &str) -> Result<Vec<Slot>, String> {
    let mut rows = Vec::with_capacity(100);
    for slot in 0..100 {
        let file = format!("{provider}/{slot:02}.json");
        let row: Slot = serde_json::from_str(&read(folder, &file)?)
            .ok()
            .filter(|r: &Slot| {
                r.slot == slot
                    && r.provider == provider
                    && !r.model.trim().is_empty()
                    && (slot >= 90 || r.result.is_err() || r.review.is_some())
            })
            .ok_or_else(|| format!("Incomplete or mismatched slot {provider}/{slot:02}"))?;
        rows.push(row);
    }
    Ok(rows)
}

fn cli_summary(rows: &[Slot]) -> Result<Value, String> {
    let mut phases = json!({});
    let mut ok = 0;
    for (name, range) in PHASES {
        let group = &rows[range];
        let model = &group[0].model;
        if group.iter().any(|row| &row.model != model) {
            return Err(format!("Mixed models in {name}"));
        }
        let durations: Vec<_> = group
            .iter()
            .filter(|row| row.result.is_ok())
            .map(|row| row.ms)
            .collect();
        ok += durations.len();
        let successful = if durations.is_empty() {
            json!({"n":0})
        } else {
            timings(&durations)?
        };
        phases[name] = json!({"model":model,"attempts":group.len(),"successful":successful});
    }
    let flags = rows[..90]
        .iter()
        .filter(|r| r.result.is_ok() && r.review == Some(true))
        .count();
    let batches = rows[90..]
        .iter()
        .filter(|r| r.result.as_ref().is_ok_and(|s| valid_batch(s)))
        .count();
    Ok(
        json!({"attempts":rows.len(),"ok":ok,"errors":rows.len()-ok,"single_review_flags":flags,
              "valid_batch_shapes":batches,"phases":phases}),
    )
}

fn blind_summary(
    folder: &Path,
    corpus: &[&str],
    outputs: &[Vec<&str>; 3],
) -> Result<Value, String> {
    let ids: Vec<usize> = (10..70).step_by(4).chain(69..80).collect();
    let table = |name: &str| -> Result<Vec<Value>, String> {
        serde_json::from_str(&read(folder, name)?)
            .ok()
            .filter(|rows: &Vec<Value>| rows.len() == ids.len())
            .ok_or_else(|| format!("Expected {} rows in {name}", ids.len()))
    };
    let blind = table("blind.json")?;
    let scores = table("blind-scores.json")?;
    let keys = table("decode.json")?;
    let mut points: [Vec<u64>; 3] = Default::default();
    let mut ties = 0;
    for (index, &id) in ids.iter().enumerate() {
        let (row, score, key) = (&blind[index], &scores[index], &keys[index]);
        let mismatch = || format!("Blind trial alignment mismatch at ID {id}");
        if row["id"] != id
            || score["id"] != id
            || row["english"] != corpus[id]
            || key.as_object().is_none_or(|mapping| mapping.len() != 3)
        {
            return Err(mismatch());
        }
        let mut seen = [false; 3];
        for letter in ["A", "B", "C"] {
            let source = SOURCES
                .iter()
                .position(|&name| key[letter] == name)
                .ok_or_else(mismatch)?;
            if seen[source] {
                return Err(mismatch());
            }
            seen[source] = true;
            let value = score[letter]
                .as_u64()
                .filter(|&n| n <= 2)
                .filter(|_| row[letter] == outputs[source][id])
                .ok_or_else(|| format!("Invalid blind output or score at ID {id}/{letter}"))?;
            points[source].push(value);
        }
        if score["A"] == score["B"] && score["B"] == score["C"] {
            ties += 1;
        }
    }
    let mut summary = json!({});
    for (source, values) in SOURCES.iter().zip(points) {
        let (ordinary, checks) = values.split_at(values.len() - 10);
        let counts = [0, 1, 2].map(|n| values.iter().filter(|&&v| n == v).count());
        summary[*source] = json!({"total":values.iter().sum::<u64>(), "counts_0_1_2":counts,
                "ordinary":ordinary.iter().sum::<u64>(), "checks":checks.iter().sum::<u64>()});
    }
    Ok(json!({"n":ids.len(),"three_way_ties":ties,"scores":summary}))
}

fn compare(root: &Path) -> Result<Value, String> {
    let folder = root.join(".local/v012");
    let corpus = read(root, "tests/fixtures/translation-trial.txt")?;
    if !corpus.is_ascii() {
        return Err("Expected an ASCII trial corpus".into());
    }
    let corpus: Vec<_> = corpus.lines().collect();
    let local: Vec<Local> = read(&folder, "local.jsonl")?
        .lines()
        .enumerate()
        .map(|(i, s)| serde_json::from_str(s).map_err(|_| format!("Invalid local row {i}")))
        .collect::<Result<_, _>>()?;
    if local.len() != 80
        || corpus.len() != 80
        || local.iter().enumerate().any(|(i, r)| {
            r.start_ms != 5000 * i as u64 || !r.error.is_null() || r.korean.trim().is_empty()
        })
    {
        return Err("Expected 80 successful local rows in fixture order at 5 s intervals".into());
    }
    let mut turns = BTreeMap::<String, usize>::new();
    for row in &local[10..70] {
        let count = row
            .input
            .get("selected_context_turns")
            .filter(|v| v.is_null() || v.is_u64())
            .ok_or("Missing or invalid selected context count")?;
        *turns.entry(count.to_string()).or_default() += 1;
    }
    let all_times: Vec<_> = local.iter().map(|r| r.translation_ms).collect();
    let review_flags = local.iter().filter(|r| !r.review.is_null()).count();
    let successful = timings(&all_times)?;
    let local_summary =
        json!({"successful":successful,"review_flags":review_flags,"matched_context_turns":turns});
    let cli_folder = root.join(".local/cli-trial");
    let remote = [
        read_cli(&cli_folder, "codex")?,
        read_cli(&cli_folder, "claude")?,
    ];
    let mut cli = json!({});
    let mut matched = json!({});
    let mut outputs: [Vec<&str>; 3] = Default::default();
    outputs[0] = local.iter().map(|r| r.korean.as_str()).collect();
    for (i, source) in SOURCES.iter().copied().enumerate() {
        let times: Vec<_> = if i == 0 {
            all_times[10..70].to_vec()
        } else {
            let rows = &remote[i - 1];
            if rows[20..90]
                .iter()
                .any(|r| !r.result.as_ref().is_ok_and(|s| !s.trim().is_empty()))
            {
                return Err(format!("Missing comparison output for {source}"));
            }
            cli[source] = cli_summary(rows)?;
            outputs[i] = rows[10..90]
                .iter()
                .map(|r| r.result.as_deref().unwrap_or(""))
                .collect();
            rows[20..80].iter().map(|r| r.ms).collect()
        };
        matched[source] = timings(&times)?;
        matched[source]["skipped_at_5s"] = json!(skipped(&times));
    }
    let blind = blind_summary(&folder, &corpus, &outputs)?;
    Ok(json!({"local":local_summary, "cli":cli, "matched":matched, "blind":blind}))
}

fn run() -> Result<Value, String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let root = match args.as_slice() {
        [] => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        [flag, path] if flag == "--root" => path.into(),
        _ => return Err("Usage: cue-translation-trial [--root REPOSITORY]".into()),
    };
    compare(&root)
}

fn main() -> ExitCode {
    match run() {
        Ok(report) => {
            println!("{report:#}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Cannot summarize saved offline trial: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_and_no_queue() {
        let sixty = (1..=60).rev().collect::<Vec<_>>();
        assert_eq!(
            timings(&sixty).unwrap(),
            json!({"n":60,"median_ms":30.5,"p95_ms":57})
        );
        assert_eq!(
            timings(&[8, 2, 5]).unwrap(),
            json!({"n":3,"median_ms":5,"p95_ms":8})
        );
        assert!(timings(&[]).is_err());
        assert_eq!(skipped(&[5000, 5001, 90000, 5000]), 1);
        assert_eq!(skipped(&[10001, 2, 3, 4]), 2);
        assert_eq!(skipped(&[5000, u64::MAX, 1]), 1);
    }

    #[test]
    fn batch_shape_does_not_assess_summary_quality() {
        let translations = vec!["문장"; 8];
        assert!(valid_batch(
            &json!({"translations":translations,"summary":"번역했습니다."}).to_string()
        ));
        for text in [
            "bad json",
            "[]",
            r#"{"summary":"x"}"#,
            r#"{"translations":["x"],"summary":"x"}"#,
        ] {
            assert!(!valid_batch(text));
        }
        assert!(!valid_batch(
            &json!({"translations":translations,"summary":" "}).to_string()
        ));
        assert!(!valid_batch(
            &json!({"translations":vec![" ";8],"summary":"요약"}).to_string()
        ));
    }
}
