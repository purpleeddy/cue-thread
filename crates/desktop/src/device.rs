//! Local resource observations only. No user, host or process identifiers are
//! returned. Dedicated graphics memory never increases host capacity.
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use linux::inference_limits;
#[cfg(windows)]
pub use windows::inference_limits;

#[derive(Debug, PartialEq, Eq)]
pub struct InferenceLimits {
    pub threads: Option<u32>,
    pub share_turns: bool,
}

#[derive(Debug)]
pub struct Device {
    pub cpu: String,
    pub gpu: String,
    pub cores: u32,
    pub total: u64,
    pub available: u64,
    pub load: f64,
}

#[derive(Debug, Clone, Copy)]
struct Time {
    total: u64,
    idle: u64,
}

type Times = BTreeMap<u32, Time>;

fn load(before: &Times, after: &Times, allowed: impl IntoIterator<Item = u32>) -> Option<f64> {
    let (mut sum, mut count) = (0., 0);
    for cpu in allowed {
        let first = before.get(&cpu)?;
        let last = after.get(&cpu)?;
        let total = last.total.checked_sub(first.total)?;
        let idle = last.idle.checked_sub(first.idle)?;
        if total == 0 || idle > total {
            return None;
        }
        sum += (total - idle) as f64 / total as f64;
        count += 1;
    }
    (count != 0).then(|| sum / f64::from(count))
}

#[cfg(any(windows, test))]
fn physical_mask(allowed: usize, masks: impl IntoIterator<Item = usize>) -> u32 {
    let mut covered = 0;
    let mut count = 0;
    for mask in masks {
        if mask & allowed != 0 {
            covered |= mask;
            count += 1;
        }
    }
    if covered & allowed == allowed {
        count
    } else {
        0
    }
}

#[cfg(any(windows, test))]
fn affinity_limits(allowed: usize, system: usize, masks: &[usize]) -> Option<InferenceLimits> {
    // Every logical CPU must belong to exactly one physical core. Missing
    // or overlapping records make comparison with the host unreliable.
    let mut covered = 0;
    for &mask in masks {
        if mask == 0 || mask & covered != 0 {
            return None;
        }
        covered |= mask;
    }
    if covered != system {
        return None;
    }
    let threads = physical_mask(allowed, masks.iter().copied());
    (threads > 0 && (threads as usize) < masks.len()).then_some(InferenceLimits {
        threads: Some(threads),
        share_turns: false,
    })
}

fn gpu_label(rows: &str) -> Option<String> {
    let (gpu, free) = rows.lines().next()?.rsplit_once(',')?;
    let free_mib = free.trim().parse::<u64>().ok()?;
    Some(format!(
        "{} (VRAM 여유 {:.1} GiB)",
        gpu.trim(),
        free_mib as f64 / 1024.
    ))
}

fn graphics(tool: &Path) -> Option<String> {
    if !tool.is_absolute() || !tool.is_file() {
        return None;
    }
    let mut command = Command::new(tool);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(::windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    let mut child = command
        .args([
            "--query-gpu=name,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let output = child.wait_with_output().ok()?;
                return gpu_label(std::str::from_utf8(&output.stdout).ok()?);
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub fn measure() -> Device {
    #[cfg(windows)]
    return windows::measure();
    #[cfg(not(windows))]
    linux::measure()
}

#[cfg(test)]
mod tests;
