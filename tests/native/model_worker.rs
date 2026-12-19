//! Minimal standalone child for stdio, timeout and cancellation tests.
//! Compile with the same Rust toolchain as the test suite. No interpreter,
//! installed models or model directory is required.
use std::{
    io::{self, BufRead, Write},
    thread,
    time::Duration,
};

fn main() -> io::Result<()> {
    let mode = std::env::args().nth(1).unwrap();
    let pause = || thread::sleep(Duration::from_secs(30));
    if mode == "loading" {
        pause();
    }
    let mut output = io::stdout().lock();
    writeln!(output, r#"{{"ready":true}}"#)?;
    output.flush()?;
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let line = line?;
        match mode.as_str() {
            "echo" => writeln!(output, "{line}")?,
            "stale" => writeln!(output, r#"{{"id":999,"text":"stale"}}"#)?,
            "decoding" => pause(),
            "stream" => {
                let finish = line.contains(r#""finish":true"#);
                writeln!(
                    output,
                    r#"{{"id":{},"is_final":{finish},"stable_text":"","text":""}}"#,
                    i + 1
                )?;
            }
            _ => panic!("unknown test mode"),
        }
        output.flush()?;
    }
    Ok(())
}
