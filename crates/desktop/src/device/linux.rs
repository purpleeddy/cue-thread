use super::{Device, InferenceLimits, Time, Times, graphics, load};
use std::{collections::BTreeSet, fs, io, path::Path, thread, time::Duration};

mod cgroups;
type Read<'a> = dyn Fn(&Path) -> Option<String> + 'a;

fn read(path: &Path) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(value) => Some(value.trim().to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        // An unreadable finite limit is distinct from an absent controller.
        Err(_) => Some(String::new()),
    }
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(key, value)| (key.trim() == name).then(|| value.trim()))
}

fn cpu_list(value: &str) -> Option<BTreeSet<u32>> {
    let mut result = BTreeSet::new();
    for group in value.split(',') {
        let (start, end) = group.split_once('-').unwrap_or((group, group));
        let start: u32 = start.parse().ok()?;
        let end: u32 = end.parse().ok()?;
        if start > end || end > u16::MAX.into() {
            return None;
        }
        result.extend(start..=end);
    }
    (!result.is_empty()).then_some(result)
}

fn physical(allowed: &BTreeSet<u32>, read: &Read<'_>) -> Option<u32> {
    let mut groups = BTreeSet::new();
    for cpu in allowed {
        let path = format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list");
        let siblings = cpu_list(&read(Path::new(&path))?)?;
        if !siblings.contains(cpu) {
            return None;
        }
        groups.insert(siblings);
    }
    Some(groups.len() as u32)
}

fn affinity(read: &Read<'_>) -> Option<BTreeSet<u32>> {
    cpu_list(field(
        &read(Path::new("/proc/self/status"))?,
        "Cpus_allowed_list",
    )?)
}

// The CPU backend sizes its pool from the host. Keep its topology-aware
// default unless the process actually has fewer cores available.
fn restricted_cores(read: &Read<'_>, parallelism: usize) -> Option<InferenceLimits> {
    let online = cpu_list(&read(Path::new("/sys/devices/system/cpu/online"))?)?;
    if parallelism >= online.len() {
        // An unrestricted small host can also saturate both workers. Leave
        // each backend's native thread count alone, even when taking turns.
        return (online.len() <= 4 && parallelism == online.len() && affinity(read)? == online)
            .then_some(InferenceLimits {
                threads: None,
                share_turns: true,
            });
    }
    let allowed = affinity(read)?;
    let host = physical(&online, read)?;
    let cores = if allowed == online {
        host
    } else {
        physical(&allowed, read)?
    };
    let threads = cores.min(parallelism as u32);
    (threads > 0 && threads < host).then_some(InferenceLimits {
        threads: Some(threads),
        // A quota can still allow parallel bursts on a larger CPU set.
        share_turns: allowed.len() <= 4,
    })
}

pub fn inference_limits() -> Option<InferenceLimits> {
    restricted_cores(&read, thread::available_parallelism().ok()?.get())
}

fn times(stat: &str) -> Times {
    stat.lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let cpu = fields.next()?.strip_prefix("cpu")?.parse().ok()?;
            // guest and guest_nice are already counted in user and nice.
            let counters = fields
                .take(8)
                .map(|v| v.parse::<u64>().ok())
                .collect::<Option<Vec<_>>>()?;
            let total = counters.iter().copied().try_fold(0u64, u64::checked_add)?;
            let idle = counters.get(3)?.checked_add(*counters.get(4)?)?;
            Some((cpu, Time { total, idle }))
        })
        .collect()
}

fn sample(read: &Read<'_>, pause: impl FnOnce()) -> Option<(u32, f64)> {
    let allowed = affinity(read)?;
    // Missing counters invalidate the load reading, not the CPU topology.
    let counters = || times(&read(Path::new("/proc/stat")).unwrap_or_default());
    let before = counters();
    pause();
    let after = counters();
    if allowed != affinity(read)? {
        return None;
    }
    Some((
        physical(&allowed, read).unwrap_or(0),
        load(&before, &after, allowed).unwrap_or(-1.),
    ))
}

fn memory(meminfo: &str, key: &str) -> u64 {
    field(meminfo, key)
        .and_then(|v| v.strip_suffix(" kB"))
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|kb| kb.checked_mul(1024))
        .unwrap_or(0)
}

pub(super) fn measure() -> Device {
    let processor = read(Path::new("/proc/cpuinfo")).unwrap_or_default();
    let cpu = field(&processor, "model name")
        .filter(|s| !s.is_empty())
        .unwrap_or(std::env::consts::ARCH);
    let memory_info = read(Path::new("/proc/meminfo")).unwrap_or_default();
    let groups = cgroups::sample(&read);
    let start = std::time::Instant::now();
    let (cores, load) =
        sample(&read, || thread::sleep(Duration::from_millis(200))).unwrap_or((0, -1.));
    let mut device = Device {
        cpu: cpu.into(),
        cores,
        load,
        total: memory(&memory_info, "MemTotal"),
        available: memory(&memory_info, "MemAvailable"),
        gpu: String::new(),
    };
    cgroups::apply(&mut device, &read, groups, start.elapsed());
    device.gpu = graphics(Path::new("/usr/bin/nvidia-smi")).unwrap_or_default();
    device
}

#[cfg(test)]
mod tests;
