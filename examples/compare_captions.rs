//! cargo run --example compare_captions -- [--strict] BEFORE_DIR AFTER_DIR [REFERENCE.txt]
//! Compare --eval-meeting results. Use --strict for a frozen regression set.
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::{env, error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, Deserialize, PartialEq)]
struct Row {
    source: String,
    source_start_ms: u64,
    source_end_ms: u64,
    #[serde(alias = "english")]
    source_text: String,
    #[serde(alias = "korean")]
    target_text: String,
    status: String,
    final_input: bool,
    local_only_input: bool,
    translating: bool,
}

fn normalize(text: &str) -> Vec<char> {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

// Bound CPU as well as memory. Never silently score a truncated transcript.
fn distance(reference: &[char], actual: &[char]) -> Result<usize> {
    if reference.is_empty() {
        return Err("empty normalized reference".into());
    }
    if reference.len().saturating_mul(actual.len()) > 25_000_000 {
        return Err("CER exceeds 25 million cells, compare shorter clips".into());
    }
    if reference.len() < actual.len() {
        return distance(actual, reference);
    }
    let mut prev: Vec<_> = (0..=actual.len()).collect();
    let mut curr = vec![0; prev.len()];
    for (i, a) in reference.iter().enumerate() {
        curr[0] = i + 1;
        for (j, b) in actual.iter().enumerate() {
            curr[j + 1] = (prev[j] + usize::from(a != b)).min(1 + curr[j].min(prev[j + 1]));
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    Ok(prev[actual.len()])
}

fn complete(summary: &Value, count: usize) -> bool {
    count > 0
        && summary["caption_count"] == count
        && summary["completed"] == true
        && summary["asr_drained"] == true
        && summary["asr_error"] == false
        && summary["stop_timed_out"] == false
        && summary["decode_error"].is_null()
        && [
            "pending_translations",
            "pending_speakers",
            "caption_dropped",
        ]
        .iter()
        .all(|k| summary[*k] == 0)
        && summary["audio"].is_object()
        && (summary["microphone_audio"].is_null() || summary["microphone_audio"].is_object())
        && ["audio", "microphone_audio"]
            .iter()
            .filter_map(|k| summary[*k].as_object())
            .all(|audio| {
                audio
                    .get("overwritten_unconsumed_samples")
                    .is_some_and(|v| v == 0)
            })
}

fn report(path: &Path, reference: Option<&[char]>) -> Result<(Vec<Row>, bool)> {
    let summary: Value = serde_json::from_slice(&fs::read(path.join("summary.json"))?)?;
    let rows: Vec<Row> = fs::read_to_string(path.join("captions.jsonl"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    let n = rows.len();
    let missing = rows
        .iter()
        .filter(|r| r.target_text.trim().is_empty() || r.source_text.trim().is_empty())
        .count();
    let errors = rows
        .iter()
        .filter(|r| r.status != "final" || !r.final_input || r.local_only_input || r.translating)
        .count();
    let mut ok = complete(&summary, n) && missing == 0 && errors == 0;
    println!(
        "{} rows={n} dropped={} failed_or_unfinished={errors} missing={missing} completed={} asr_error={} decode_error={}",
        path.display(),
        summary["caption_dropped"],
        summary["completed"],
        summary["asr_error"],
        summary["decode_error"]
    );
    let english = summary["target"] == "en";
    if english {
        let other = Regex::new(r"[\p{Alphabetic}&&\P{Latin}]")?;
        let contaminated = rows
            .iter()
            .filter(|r| other.is_match(&r.target_text))
            .count();
        let eligible = rows
            .iter()
            .filter(|r| !r.source_text.trim().is_empty() && !other.is_match(&r.source_text));
        let total = eligible.clone().count();
        let changed = eligible.filter(|r| r.source_text != r.target_text).count();
        println!("  non_latin={contaminated} passthrough_eligible={total} changed={changed}");
        ok &= contaminated == 0 && changed == 0;
    }
    let key = if english {
        "final_target"
    } else {
        "final_korean"
    };
    let onset = if english {
        "first_matching_target"
    } else {
        "first_matching_korean"
    };
    let matched = &summary["caption_latency"][onset];
    println!(
        "  {onset} p50_ms={} p95_ms={} coverage={}/{n}",
        matched["p50_ms"], matched["p95_ms"], matched["count"]
    );
    for suffix in ["", "_from_last_voice"] {
        let name = format!("{key}{suffix}");
        let stats = &summary["caption_latency"][&name];
        let count = stats["count"].as_u64().ok_or("missing latency count")?;
        println!(
            "  {name} p50_ms={} p95_ms={} coverage={count}/{n}",
            stats["p50_ms"], stats["p95_ms"]
        );
        ok &= if suffix.is_empty() {
            count == n as u64
        } else {
            count <= n as u64
        };
    }
    if let Some(reference) = reference {
        let actual: Vec<_> = rows
            .iter()
            .flat_map(|r| normalize(&r.source_text))
            .collect();
        let edits = distance(reference, &actual)?;
        println!(
            "  ASR CER={:.2}% ({edits}/{})",
            100.0 * edits as f64 / reference.len() as f64,
            reference.len()
        );
    }
    Ok((rows, ok))
}

fn compare(a: &[Row], b: &[Row]) {
    fn boundary(r: &Row) -> (&str, u64, u64) {
        (&r.source, r.source_start_ms, r.source_end_ms)
    }
    println!(
        "equal boundaries={} source={} output={} status={}",
        a.iter().map(boundary).eq(b.iter().map(boundary)),
        a.iter()
            .map(|r| &r.source_text)
            .eq(b.iter().map(|r| &r.source_text)),
        a.iter()
            .map(|r| &r.target_text)
            .eq(b.iter().map(|r| &r.target_text)),
        a.iter().map(|r| &r.status).eq(b.iter().map(|r| &r.status))
    );
    for (sign, rows, other) in [("-", a, b), ("+", b, a)] {
        for r in rows.iter().filter(|r| !other.contains(r)) {
            println!(
                "{sign} {} {}..{} {} {:?} => {:?}",
                r.source,
                r.source_start_ms,
                r.source_end_ms,
                r.status,
                r.source_text,
                r.target_text
            );
        }
    }
}

fn main() -> Result<()> {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    let strict = args.first().is_some_and(|a| a == "--strict");
    if strict {
        args.remove(0);
    }
    if !(2..=3).contains(&args.len()) {
        return Err(
            "usage: compare_captions [--strict] BEFORE_DIR AFTER_DIR [REFERENCE.txt]".into(),
        );
    }
    let reference = args
        .get(2)
        .map(fs::read_to_string)
        .transpose()?
        .as_deref()
        .map(normalize);
    let (a, ok_a) = report(Path::new(&args[0]), reference.as_deref())?;
    let (b, ok_b) = report(Path::new(&args[1]), reference.as_deref())?;
    compare(&a, &b);
    if !ok_a || !ok_b {
        return Err("incomplete or failed replay".into());
    }
    if strict && a != b {
        return Err("caption boundaries, content or status changed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cer_counts_characters_and_bounds_work() {
        let a = normalize("안녕, A!");
        assert_eq!(distance(&a, &normalize("안 녕a")).unwrap(), 0);
        assert_eq!(distance(&a, &normalize("안녕b!")).unwrap(), 1);
        assert_eq!(distance(&a, &normalize("안녕abc")).unwrap(), 2);
        assert_eq!(distance(&a, &[]).unwrap(), 3);
        assert!(distance(&[], &a).is_err());
        assert!(distance(&vec!['x'; 5001], &vec!['y'; 5000]).is_err());
    }

    #[test]
    fn rejects_incomplete_or_dropped_run() {
        let mut s = serde_json::json!({"completed":true,"caption_count":1,"asr_drained":true,"asr_error":false,
            "stop_timed_out":false,"pending_translations":0,"pending_speakers":0,"caption_dropped":0});
        assert!(!complete(&s, 1));
        s["audio"] = serde_json::json!({"overwritten_unconsumed_samples":0});
        assert!(complete(&s, 1));
        assert!(!complete(&s, 0));
        s["caption_dropped"] = 1.into();
        assert!(!complete(&s, 1));
        s["caption_dropped"] = 0.into();
        s["completed"] = false.into();
        assert!(!complete(&s, 1));
    }
}
