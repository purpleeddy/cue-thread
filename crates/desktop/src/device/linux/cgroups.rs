//! Honor Linux container budgets, including siblings sharing parent quotas.
use super::{Device, Read};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    time::Duration,
};

fn absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|v| matches!(v, Component::ParentDir))
}

fn mount_path(raw: &str) -> Option<PathBuf> {
    // mountinfo encodes whitespace and backslashes as octal bytes.
    let mut bytes = raw.bytes();
    let mut decoded = Vec::new();
    while let Some(value) = bytes.next() {
        match value {
            b'\\' => {
                let digits = [bytes.next()?, bytes.next()?, bytes.next()?];
                decoded.push(u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 8).ok()?);
            }
            byte => decoded.push(byte),
        }
    }
    let path = PathBuf::from(String::from_utf8(decoded).ok()?);
    absolute(&path).then_some(path)
}

fn directories(read: &Read<'_>) -> Vec<(String, PathBuf)> {
    let membership = read(Path::new("/proc/self/cgroup")).unwrap_or_default();
    let mut groups = HashMap::new();
    for line in membership.lines() {
        let fields: Vec<_> = line.splitn(3, ':').collect();
        if let &[id, controllers, path] = fields.as_slice()
            && id.parse::<u32>().is_ok()
            && absolute(Path::new(path))
        {
            for controller in controllers.split(',') {
                groups.insert(controller, Path::new(path));
            }
        }
    }

    let info = read(Path::new("/proc/self/mountinfo")).unwrap_or_default();
    let mut mounts = Vec::new();
    let mut seen = HashSet::new();
    for line in info.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let fields: Vec<_> = before.split_whitespace().collect();
        let fs: Vec<_> = after.split_whitespace().collect();
        if fields.len() < 5 || fs.len() < 3 {
            continue;
        }
        let controllers = match fs[0] {
            "cgroup2" => "",
            "cgroup" => fs[2],
            _ => continue,
        };
        let Some(root) = mount_path(fields[3]) else {
            continue;
        };
        let Some(point) = mount_path(fields[4]) else {
            continue;
        };
        for controller in controllers
            .split(',')
            .filter(|c| matches!(*c, "" | "cpu" | "memory"))
        {
            seen.insert(controller);
            mounts.push((controller, root.clone(), point.clone()));
        }
    }
    // Some restricted procfs mounts omit mountinfo while still exposing the
    // standard locations.
    for (controller, name) in [
        ("", ""),
        ("cpu", "cpu"),
        ("cpu", "cpu,cpuacct"),
        ("memory", "memory"),
    ] {
        if !seen.contains(controller) {
            mounts.push((
                controller,
                PathBuf::from("/"),
                Path::new("/sys/fs/cgroup").join(name),
            ));
        }
    }
    let mut result = Vec::new();
    for (controller, root, point) in mounts {
        let group = groups.get(controller).copied().unwrap_or(Path::new("/"));
        // A private cgroup namespace may already report a mount-relative path.
        let relative = group
            .strip_prefix(root)
            .or_else(|_| group.strip_prefix("/"))
            .unwrap();
        let directory = point.join(relative);
        for parent in directory.ancestors().take_while(|p| p.starts_with(&point)) {
            result.push((controller.to_owned(), parent.to_path_buf()));
        }
    }
    result
}

fn cpu_limit(directory: &Path, v1: bool, read: &Read<'_>) -> Option<f64> {
    let text = read(&directory.join(if v1 { "cpu.cfs_quota_us" } else { "cpu.max" }))?;
    if v1 && text == "-1" {
        return None;
    }
    let period;
    let (quota, period) = if v1 {
        period = read(&directory.join("cpu.cfs_period_us")).unwrap_or_default();
        (text.as_str(), period.as_str())
    } else {
        let mut fields = text.split_whitespace();
        match (fields.next(), fields.next(), fields.next()) {
            (Some(q), Some(p), None) => (q, p),
            _ => return Some(0.),
        }
    };
    let Ok(period) = period.parse::<u64>() else {
        return Some(0.);
    };
    if period == 0 {
        return Some(0.);
    }
    if !v1 && quota == "max" {
        return None;
    }
    Some(quota.parse::<u64>().unwrap_or(0) as f64 / period as f64)
}

fn usage_us(directory: &Path, v1: bool, read: &Read<'_>) -> Option<u64> {
    if v1 {
        return Some(
            read(&directory.join("cpuacct.usage"))?
                .parse::<u64>()
                .ok()?
                / 1_000,
        );
    }
    read(&directory.join("cpu.stat"))?
        .lines()
        .find_map(|row| row.strip_prefix("usage_usec ")?.trim().parse().ok())
}

pub(super) struct Group {
    controller: String,
    directory: PathBuf,
    usage: Option<u64>,
}

pub(super) fn sample(read: &Read<'_>) -> Vec<Group> {
    directories(read)
        .into_iter()
        .map(|(controller, directory)| {
            let usage = match controller.as_str() {
                "memory" => None,
                _ => usage_us(&directory, !controller.is_empty(), read),
            };
            Group {
                controller,
                directory,
                usage,
            }
        })
        .collect()
}

// Reading or verifying a model can fill the cgroup's file cache. Count
// only clean inactive pages, conservatively excluding all mapped files.
fn inactive_cache(stat: &str, v1: bool, usage: u64) -> Option<u64> {
    let fields = if v1 {
        [
            "total_inactive_file",
            "total_mapped_file",
            "total_dirty",
            "total_writeback",
        ]
    } else {
        [
            "inactive_file",
            "file_mapped",
            "file_dirty",
            "file_writeback",
        ]
    };
    let mut counts = [None; 4];
    for line in stat.lines() {
        let mut row = line.split_ascii_whitespace();
        let Some(name) = row.next() else { continue };
        let Some(i) = fields.iter().position(|key| *key == name) else {
            continue;
        };
        let bytes = row.next()?.parse::<u64>().ok()?;
        if bytes > usage || row.next().is_some() || counts[i].replace(bytes).is_some() {
            return None;
        }
    }
    let [inactive, mapped, dirty, writing] = counts;
    inactive?
        .checked_sub(mapped?)?
        .checked_sub(dirty?)?
        .checked_sub(writing?)
}

pub(super) fn apply(device: &mut Device, read: &Read<'_>, groups: Vec<Group>, elapsed: Duration) {
    let mut incomplete_load = device.load < 0.;
    for Group {
        controller,
        directory,
        usage,
    } in groups
    {
        let v1 = !controller.is_empty();
        if controller != "memory"
            && let Some(limit) = cpu_limit(&directory, v1, read)
        {
            // A busy four-core quota can look idle averaged over a larger host.
            // Only whole cores qualify for a preset, but load uses the exact quota.
            device.cores = device.cores.min(limit as u32);
            let capacity = elapsed.as_secs_f64() * 1e6 * limit;
            let consumed =
                usage.and_then(|start| usage_us(&directory, v1, read)?.checked_sub(start));
            if let Some(us) = consumed
                && capacity > 0.
            {
                device.load = device.load.max(us as f64 / capacity).min(1.);
            } else {
                incomplete_load = true;
            }
        }
        if controller == "cpu" {
            continue;
        }
        let (cap, current) = if v1 {
            ("memory.limit_in_bytes", "memory.usage_in_bytes")
        } else {
            ("memory.max", "memory.current")
        };
        let Some(raw) = read(&directory.join(cap)) else {
            continue;
        };
        if raw == if v1 { "-1" } else { "max" } {
            continue;
        }
        let Ok(limit) = raw.parse::<u64>() else {
            device.available = 0;
            continue;
        };
        if v1 && limit >= 1 << 60 {
            continue;
        } // page-aligned LONG_MAX
        device.total = device.total.min(limit);
        let available = read(&directory.join(current))
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&usage| usage <= limit)
            .map_or(0, |usage| {
                let cache = read(&directory.join("memory.stat"))
                    .and_then(|stat| inactive_cache(&stat, v1, usage))
                    .unwrap_or_default();
                limit - usage + cache
            });
        device.available = device.available.min(available);
    }
    // A missing counter rules out automatic testing. A known busy host or
    // quota must still defer manual testing at Device::resource_warning's CPU limit.
    if incomplete_load && device.load < 0.65 {
        device.load = -1.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combined_load(host: f64, child: Option<u64>, parent: Option<u64>) -> f64 {
        let mut device = Device {
            cpu: String::new(),
            gpu: String::new(),
            cores: 4,
            total: 8 << 30,
            available: 4 << 30,
            load: host,
        };
        let groups = ["/parent/app", "/parent"].map(|directory| Group {
            controller: String::new(),
            directory: directory.into(),
            usage: Some(40_000),
        });
        let read = |path: &Path| match path.to_str()? {
            "/parent/app/cpu.max" | "/parent/cpu.max" => Some("400000 100000".into()),
            "/parent/app/cpu.stat" => Some(format!("usage_usec {}", child?)),
            "/parent/cpu.stat" => Some(format!("usage_usec {}", parent?)),
            _ => None,
        };
        apply(
            &mut device,
            &read,
            groups.into(),
            Duration::from_millis(200),
        );
        device.load
    }

    #[test]
    fn missing_or_reset_quota_counters_cannot_hide_a_busy_host() {
        let idle = Some(40_000);
        for missing in [None, Some(39_999)] {
            assert_eq!(combined_load(0.75, missing, idle), 0.75);
            assert_eq!(combined_load(0.65, missing, idle), 0.65);
            assert_eq!(combined_load(0.64, missing, idle), -1.);
        }
    }

    #[test]
    fn busy_quota_survives_incomplete_counters_in_either_order() {
        // Four cores over 200 ms give 800,000 µs of capacity.
        let busy = Some(40_000 + 520_000);
        for host in [-1., 0.2] {
            assert_eq!(combined_load(host, None, busy), 0.65);
            assert_eq!(combined_load(host, busy, None), 0.65);
            assert_eq!(combined_load(host, None, Some(440_000)), -1.);
        }
    }
}
