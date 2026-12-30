//! Minimal standalone child for stdio, timeout and cancellation tests.
//! Compile with the same Rust toolchain as the test suite. No interpreter,
//! installed models or model directory is required.
use std::{
    io::{self, BufRead, Write},
    thread,
    time::Duration,
};

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap();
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
            "script" => {
                if args.next().as_ref() != Some(&line) {
                    writeln!(output, "{{}}")?;
                    return Ok(());
                }
                // A request with no reply simulates a disconnect during inference.
                let Some(reply) = args.next() else {
                    return Ok(());
                };
                writeln!(output, "{reply}")?;
            }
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
