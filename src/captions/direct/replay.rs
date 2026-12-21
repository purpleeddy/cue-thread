//! Offline diagnostic for public test clips only. No network, audio or model calls.
//! Each input line is elapsed seconds, a space, then a bridge JSON event.
use super::*;
use serde_json::json;

fn compact(text: &str) -> String {
    text.split_whitespace().collect()
}

#[test]
#[ignore = "set CUETHREAD_LIVE_LOGS to a path list of public transcript logs"]
fn replay_public_transcripts() {
    let paths = std::env::var_os("CUETHREAD_LIVE_LOGS").expect("set CUETHREAD_LIVE_LOGS");
    for path in std::env::split_paths(&paths) {
        let data = std::fs::read_to_string(&path).unwrap();
        let english_target = match std::env::var("CUETHREAD_LIVE_TARGET").as_deref() {
            Ok("en") => true,
            Ok("ko") => false,
            _ => panic!("set CUETHREAD_LIVE_TARGET to en or ko"),
        };
        let mut c = Captions {
            english_target,
            ..Default::default()
        };
        let mut rows = DirectRows::default();
        let mut inputs = [Stream::default(), Stream::default()];
        let mut previous = Vec::<(String, String)>::new();
        let mut displaced = 0;
        let mut changes = 0;
        let mut costs = Vec::new();
        let mut first = [None; 2];
        let mut received = [None; 2];
        let mut connect_ms = None;
        let mut last_ms = 0;
        let mut splits = Vec::new();
        let mut last_rows = 0;
        for line in data.lines() {
            let (sec, data) = line.split_once(' ').unwrap();
            let sec = sec.parse::<f64>().unwrap();
            let ms = (sec * 1000.).round() as i64;
            assert!(sec.is_finite() && sec >= 0. && ms >= last_ms);
            last_ms = ms;
            let x: serde_json::Value = serde_json::from_str(data).unwrap();
            match x["event"].as_str() {
                Some("ready") => {
                    connect_ms = x["connect_ms"].as_u64();
                    continue;
                }
                Some("delta" | "done") => (),
                Some("error") => panic!("bridge error in {}", path.display()),
                _ => continue,
            }
            let text = x["text"].as_str().unwrap();
            let assistant = match x["role"].as_str() {
                Some("assistant") => true,
                Some("user") => false,
                _ => panic!("invalid transcript role"),
            };
            if text.contains(char::is_alphanumeric) {
                received[assistant as usize].get_or_insert(ms);
            }
            let done = x["event"] == "done";
            let media_ms = x["media_ms"].as_i64().unwrap_or(ms);
            inputs[assistant as usize].update(done, text, !assistant, media_ms);
            let then = Instant::now();
            rows.push(&mut c, InputSource::System, media_ms, assistant, done, text);
            costs.push(then.elapsed().as_micros());
            let current: Vec<_> = c
                .entries
                .iter()
                .map(|r| (compact(&r.english), compact(&r.korean)))
                .collect();
            for (a, b) in &current {
                for (i, field) in [a, b].iter().enumerate() {
                    if field.contains(char::is_alphanumeric) {
                        first[i].get_or_insert(ms);
                    }
                }
            }
            let source: String = current.iter().map(|r| r.0.as_str()).collect();

            assert_eq!(source, compact(&inputs[0].text), "source at {ms}");
            verify_target(&current, &inputs[1].text, c.english_target);
            // A newly appended token should not move previously readable
            // characters across a boundary, except for the initial split.
            if current.len() > last_rows {
                splits.push(ms);
                last_rows = current.len();
            }
            if current.len() <= previous.len() {
                for (i, (a, b)) in previous.iter().enumerate() {
                    if current
                        .get(i)
                        .is_none_or(|(x, y)| !x.starts_with(a) || !y.starts_with(b))
                    {
                        displaced += 1;
                    }
                }
            }
            if current != previous {
                changes += 1;
            }
            previous = current;
        }
        rows.finish(&mut c);
        assert!(!inputs[0].text.trim().is_empty());
        let saved = c.archive();
        let joined: String = saved.iter().map(|r| r.english.as_str()).collect();
        assert_eq!(compact(&joined), compact(&inputs[0].text));
        verify_target(
            &saved
                .iter()
                .map(|r| (compact(&r.english), compact(&r.korean)))
                .collect::<Vec<_>>(),
            &inputs[1].text,
            c.english_target,
        );
        costs.sort_unstable();
        let pairs: Vec<_> = saved
            .iter()
            .map(|r| json!([r.at_ms, r.end_ms, r.english, r.korean]))
            .collect();
        eprintln!(
            "LIVE {}",
            json!({
                "file": path.file_name().unwrap().to_str(),
                "connect_ms": connect_ms, "received_ms": received, "first_ms": first,
                "events": costs.len(), "changed": changes, "moved": displaced,
                "p95_us": costs[costs.len()*95/100],
                "split_ms": splits, "rows": pairs,
            })
        );
    }
}

// Passthrough rows are the only legal additions to the server stream.
fn verify_target(rows: &[(String, String)], text: &str, english: bool) {
    let text = compact(text);
    let mut prefixes = vec![text.as_str()];
    for (a, b) in rows {
        let mut next = Vec::new();
        for rem in prefixes {
            if let Some(tail) = rem.strip_prefix(b) {
                next.push(tail);
            }
            if a == b && spoken_in(a, english) {
                next.push(rem);
            }
        }
        next.sort_unstable();
        next.dedup();
        prefixes = next;
    }
    assert!(prefixes.contains(&""), "lost translation text");
}
