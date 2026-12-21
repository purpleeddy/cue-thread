//! Opt-in evaluation of a packaged recognizer. Keep both transcripts and
//! recording paths out of the report, including on validation failure.
use crate::models::Models;
use regex::{Captures, Regex};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, sync::LazyLock, time::Instant};

#[derive(Deserialize)]
struct Clip {
    pcm: PathBuf,
    #[serde(rename = "ref")]
    reference: String,
    sha: String,
}

// A corpus can mix "15" and "fifteen". Keep units and the polarity of
// contractions, and never expand a sequence with significant leading zeros.
fn cardinal(n: usize) -> String {
    const SMALL: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "ten", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let (mut head, rest) = match n {
        0..=19 => return SMALL[n].to_owned(),
        20..=99 => (TENS[n / 10].to_owned(), n % 10),
        100..=999 => (format!("{} hundred", SMALL[n / 100]), n % 100),
        _ => (format!("{} thousand", SMALL[n / 1000]), n % 1000),
    };
    if rest > 0 {
        head.push(' ');
        head.push_str(&cardinal(rest));
    }
    head
}

fn words(text: &str) -> Vec<String> {
    static GROUPED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b[1-9][0-9]{0,2}(?:,[0-9]{3})+\b").unwrap());
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:0|[1-9][0-9]{0,3})\b").unwrap());
    static INITIALS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b[a-z](?:[ .-]+[a-z])+\b").unwrap());
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\pL+(?:'\pL+)*|\pN+").unwrap());
    let text = text
        .to_lowercase()
        .replace('’', "'")
        .replace('%', " percent ")
        .replace("per cent", "percent")
        .replace('$', " dollars ");
    let text = GROUPED.replace_all(&text, |n: &Captures<'_>| n[0].replace(',', ""));
    let text = NUMBER.replace_all(&text, |n: &Captures<'_>| cardinal(n[0].parse().unwrap()));
    let text = INITIALS.replace_all(&text, |s: &Captures<'_>| s[0].replace([' ', '.', '-'], ""));
    WORD.find_iter(&text)
        .flat_map(|m| {
            match m.as_str() {
                "don't" => "do not",
                "can't" | "cannot" => "can not",
                "won't" => "will not",
                "didn't" => "did not",
                "shouldn't" => "should not",
                "mustn't" => "must not",
                "wouldn't" => "would not",
                "couldn't" => "could not",
                "mightn't" => "might not",
                "kg" => "kilograms",
                "km" => "kilometers",
                "gb" => "gigabytes",
                "mb" => "megabytes",
                "grey" => "gray",
                "litres" => "liters",
                "metres" => "meters",
                word => word,
            }
            .split_whitespace()
            .map(str::to_owned)
        })
        .collect()
}

fn distance<T: Eq>(reference: &[T], output: &[T]) -> usize {
    let mut row: Vec<_> = (0..=output.len()).collect();
    for (i, a) in reference.iter().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, b) in output.iter().enumerate() {
            let cost = (row[j].min(row[j + 1]) + 1).min(diagonal + usize::from(a != b));
            diagonal = std::mem::replace(&mut row[j + 1], cost);
        }
    }
    row[output.len()]
}

#[test]
fn spelling_variants_do_not_hide_omissions() {
    let reference = words("I won't buy 15 kg. The U.S. price rose 25%.");
    let output = words("I will not buy fifteen kilograms. The US price rose twenty-five per cent.");
    assert_eq!(distance(&reference, &output), 0);
    assert_eq!(words("1,920"), words("one thousand nine hundred twenty"));
    assert_ne!(words("0123"), words("123"));
    assert_eq!(distance(&words("Do not deploy"), &words("Do deploy")), 1);
    assert_eq!(distance(&words("One"), &words("One two")), 1);
    assert_eq!(distance(&words("Three Four"), &words("")), 2);
}

#[test]
#[ignore = "requires a release executable, installed models and local PCM reference manifest"]
fn score_streaming_recognition() -> Result<(), String> {
    let required = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| format!("Set {key}"))
    };
    let manifest = required("CUETHREAD_TEST_MANIFEST")?;
    let exe = required("CUETHREAD_TEST_EXECUTABLE")?;
    if !exe.is_absolute() || !exe.is_file() {
        return Err("Specify the absolute path of the packaged binary".into());
    }
    let records: Vec<Clip> =
        serde_json::from_slice(&fs::read(&manifest).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Invalid reference manifest near line {}", e.line()))?;
    let mut model =
        Models::new().with_asr_evaluation_model(Some(&required("CUETHREAD_TEST_ASR")?))?;
    let automatic = env::var("CUETHREAD_BILINGUAL").as_deref() == Ok("1");
    model.set_bilingual_recognition(automatic);
    let normalize = |s: &str| {
        if automatic {
            s.to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .map(|c| c.to_string())
                .collect()
        } else {
            words(s)
        }
    };
    let mut elapsed = Vec::new();
    let (mut units, mut errors, mut revisions, mut blank) = (0, 0, 0, 0);
    for (i, clip) in records.iter().enumerate() {
        let fail = || {
            format!(
                "Invalid 16 kHz mono S16LE audio or reference on row {}",
                i + 1
            )
        };
        let path = manifest.with_file_name(&clip.pcm);
        if !matches!(fs::metadata(&path), Ok(m) if m.is_file() && (2..=416_000).contains(&m.len()))
        {
            return Err(fail());
        }
        let bytes = fs::read(path).map_err(|_| fail())?;
        let reference = normalize(&clip.reference);
        if bytes.len() % 2 != 0
            || format!("{:x}", Sha256::digest(&bytes)) != clip.sha
            || reference.is_empty()
        {
            return Err(fail());
        }
        let audio: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect();
        model.stream_start()?;
        let mut previous = Vec::new();
        for (index, chunk) in audio.chunks(8000).enumerate() {
            let finish = index * 8000 + chunk.len() == audio.len();
            let started = Instant::now();
            let result = model.stream_append(chunk, finish)?;
            let ms = started.elapsed().as_secs_f64() * 1000.;
            if !finish && result.decoded_chunks == 0 {
                continue;
            }
            elapsed.push(ms);
            let current = normalize(&result.text);
            revisions += usize::from(!current.starts_with(&previous));
            previous = current;
        }
        blank += usize::from(previous.is_empty());
        units += reference.len();
        errors += distance(&reference, &previous);
    }
    if elapsed.is_empty() {
        return Err("No audio in the reference manifest".into());
    }
    elapsed.sort_unstable_by(f64::total_cmp);
    let pct = |p: usize| elapsed[(elapsed.len() * p).div_ceil(100) - 1];
    eprintln!(
        "{} clips, {} blanks, {errors}/{units} {} ({:.2}%), {} updates, {revisions} revisions, p50 {:.1} ms, p95 {:.1} ms",
        records.len(),
        blank,
        if automatic {
            "character errors"
        } else {
            "word errors"
        },
        100. * errors as f64 / units as f64,
        elapsed.len(),
        pct(50),
        pct(95)
    );
    Ok(())
}
