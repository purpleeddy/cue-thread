use super::*;
use std::{cell::Cell, collections::HashMap};

const GIB: u64 = 1 << 30;

#[test]
fn inference_caps_only_restricted_physical_cores() {
    let limit = |allowed: &str, threads| {
        restricted_cores(
            &|path| match path.to_str()? {
                "/sys/devices/system/cpu/online" => Some("0-7".into()),
                "/proc/self/status" => Some(format!("Cpus_allowed_list:\t{allowed}")),
                path => {
                    let cpu: u32 = path
                        .strip_prefix("/sys/devices/system/cpu/cpu")?
                        .strip_suffix("/topology/thread_siblings_list")?
                        .parse()
                        .ok()?;
                    let core = cpu % 4;
                    Some(format!("{core},{}", core + 4))
                }
            },
            threads,
        )
    };
    assert_eq!(limit("0-7", 8), None);
    assert_eq!(limit("0-7", 6), None);
    assert_eq!(
        limit("0-7", 3),
        Some(InferenceLimits {
            threads: Some(3),
            share_turns: false
        })
    );
    assert_eq!(limit("0-3", 4), None);
    assert_eq!(
        limit("0,2,4,6", 4),
        Some(InferenceLimits {
            threads: Some(2),
            share_turns: true
        })
    );
    assert_eq!(
        limit("0,2,4,6", 1),
        Some(InferenceLimits {
            threads: Some(1),
            share_turns: true
        })
    );
    assert_eq!(limit("bad", 2), None);
    assert_eq!(restricted_cores(&|_| None, 2), None);
}

#[test]
fn only_verified_small_hosts_share_turns_without_a_thread_cap() {
    let policy = |online: &str, allowed: &str, threads| {
        restricted_cores(
            &|path| match path.to_str()? {
                "/sys/devices/system/cpu/online" => Some(online.into()),
                "/proc/self/status" => Some(format!("Cpus_allowed_list:\t{allowed}")),
                _ => None,
            },
            threads,
        )
    };
    for (online, threads) in [("0", 1), ("1,4", 2), ("0-3", 4)] {
        assert_eq!(
            policy(online, online, threads),
            Some(InferenceLimits {
                threads: None,
                share_turns: true,
            })
        );
    }
    assert_eq!(policy("0-4", "0-4", 5), None);
    assert_eq!(policy("0-3", "0-2", 4), None);
    assert_eq!(policy("0-3", "0-3", 8), None);
    assert_eq!(policy("0-3", "", 4), None);
}

#[test]
fn logical_siblings_and_saturated_affinity_do_not_overcount_cores() {
    let selected = [1, 3, 5, 17, 19, 21];
    let after = Cell::new(false);
    let read = |path: &Path| match path.to_str()? {
        "/proc/self/status" => Some("Cpus_allowed_list:\t1,3,5,17,19,21".into()),
        "/proc/stat" => Some(
            (0..32)
                .map(|cpu| {
                    let busy = after.get() && selected.contains(&cpu);
                    let user = if busy { 100 } else { 0 };
                    let idle = if !busy && after.get() { 100 } else { 0 };
                    format!("cpu{cpu} {user} 0 0 {idle} 0 0 0 0 0 0\n")
                })
                .collect(),
        ),
        path => {
            let cpu: u32 = path
                .strip_prefix("/sys/devices/system/cpu/cpu")?
                .strip_suffix("/topology/thread_siblings_list")?
                .parse()
                .ok()?;
            Some(format!("{},{}", cpu % 16, cpu % 16 + 16))
        }
    };
    assert_eq!(sample(&read, || after.set(true)), Some((3, 1.)));
    let allowed = cpu_list("0-31").unwrap();
    assert_eq!(physical(&allowed, &read), Some(16));
    assert_eq!(physical(&allowed, &|_| None), None);
    assert_eq!(physical(&allowed, &|_| Some("invalid".into())), None);
    assert_eq!(physical(&allowed, &|_| Some("0".into())), None);
}

#[test]
fn unavailable_or_stale_counters_preserve_physical_cores() {
    let counters = "cpu0 100 0 0 100 0\ncpu1 120 0 0 120 0";
    for (before, after) in [
        (None, Some(counters)),
        (Some(counters), None),
        (Some(counters), Some(counters)),
        (Some(counters), Some("cpu0 120 0 0 120 0\ncpu1 malformed")),
        (Some(counters), Some("cpu0 50 0 0 50 0\ncpu1 140 0 0 140 0")),
    ] {
        let stat = Cell::new(before);
        let read = |path: &Path| match path.to_str()? {
            "/proc/self/status" => Some("Cpus_allowed_list: 0-1".into()),
            "/proc/stat" => stat.get().map(str::to_owned),
            _ => Some("0,1".into()),
        };
        assert_eq!(sample(&read, || stat.set(after)), Some((1, -1.)));
    }
}

#[test]
fn malformed_or_changing_cpu_mask_is_unknown() {
    for value in ["", "-1", "3-0", "0,2-4,", "0..2", "0-999999999"] {
        assert!(cpu_list(value).is_none(), "{value}");
    }
    let changed = Cell::new(false);
    let read = |path: &Path| match path.to_str()? {
        "/proc/self/status" => Some(format!("Cpus_allowed_list: {}", u8::from(changed.get()))),
        "/proc/stat" => Some("cpu0 0 0 0 0 0".into()),
        _ => Some("0".into()),
    };
    assert!(sample(&read, || changed.set(true)).is_none());
    assert!(sample(&|_| None, || {}).is_none());
    let memory_info = "MemTotal:        8192 kB\nMemAvailable:    1024 kB";
    assert_eq!(memory(memory_info, "MemTotal"), 8192 * 1024);
    assert_eq!(memory(memory_info, "MemAvailable"), 1024 * 1024);
    assert_eq!(memory("MemTotal: invalid", "MemTotal"), 0);
}

fn host() -> Device {
    Device {
        cpu: "CPU".into(),
        gpu: "GPU".into(),
        cores: 16,
        total: 32 * GIB,
        available: 24 * GIB,
        load: 0.1,
    }
}

fn limits(files: &HashMap<&str, String>) -> (u32, u64, u64) {
    let mut device = host();
    let read = |path: &Path| files.get(path.to_str()?).cloned();
    cgroups::apply(
        &mut device,
        &read,
        cgroups::sample(&read),
        Duration::from_millis(200),
    );
    (device.cores, device.total, device.available)
}

#[test]
fn cpu_load_counts_shared_quota_even_when_other_cores_are_idle() {
    let measure = |quota: &str, end: Option<u64>, host_load| {
        let usage = Cell::new(Some(40_000));
        let read = |path: &Path| match path.to_str()? {
            "/proc/self/cgroup" => Some("0::/app".to_owned()),
            "/sys/fs/cgroup/app/cpu.max" => Some("max 100000".to_owned()),
            "/sys/fs/cgroup/cpu.max" => Some(format!("{quota} 100000")),
            "/sys/fs/cgroup/cpu.stat" => Some(format!("usage_usec {}\nuser_usec 0", usage.get()?)),
            _ => None,
        };
        let mut device = host();
        device.load = host_load;
        let before = cgroups::sample(&read);
        usage.set(end);
        cgroups::apply(&mut device, &read, before, Duration::from_millis(200));
        (device.cores, device.load)
    };
    assert_eq!(measure("400000", Some(840_000), 0.29), (4, 1.));
    assert_eq!(measure("250000", Some(290_000), 0.10), (2, 0.5));
    assert_eq!(measure("400000", Some(100_000), 0.75), (4, 0.75));
    assert_eq!(measure("400000", Some(960_000), 0.), (4, 1.));
    assert_eq!(measure("400000", Some(1), 0.29), (4, -1.));
    assert_eq!(measure("400000", None, 0.29), (4, -1.));
    assert_eq!(measure("max", None, 0.29), (16, 0.29));
}

#[test]
fn cgroup_v2_escaped_mount_and_shared_parent_budget() {
    let mut files = HashMap::from([
        ("/proc/self/cgroup", "0::/tenant/session/app".into()),
        (
            "/proc/self/mountinfo",
            r"5 4 0:1 /tenant /cpu\040limits rw - cgroup2 cgroup rw".into(),
        ),
        ("/cpu limits/session/app/cpu.max", "700000 100000".into()),
        ("/cpu limits/session/app/memory.max", (4 * GIB).to_string()),
        ("/cpu limits/session/app/memory.current", GIB.to_string()),
        ("/cpu limits/session/cpu.max", "250000 100000".into()),
        ("/cpu limits/session/memory.max", (8 * GIB).to_string()),
        ("/cpu limits/session/memory.current", (7 * GIB).to_string()),
        ("/cpu limits/cpu.max", "max 100000".into()),
        ("/cpu limits/memory.max", "max".into()),
        ("/cpu.max", "100000 100000".into()),
    ]);
    assert_eq!(limits(&files), (2, 4 * GIB, GIB));
    files.insert(
        "/cpu limits/session/memory.stat",
        format!(
            "inactive_file {}\nfile_mapped 0\nfile_dirty 0\nfile_writeback 0",
            5 * GIB
        ),
    );
    // The leaf is now more restrictive than the parent.
    assert_eq!(limits(&files), (2, 4 * GIB, 3 * GIB));
}

#[test]
fn cgroup_v1_separate_controllers_and_unlimited_leaf() {
    let mut files = HashMap::from([
        ("/proc/self/cgroup","4:cpu,cpuacct:/p/app\n3:memory:/m/app".into()),
        ("/proc/self/mountinfo","5 4 0:1 / /cpu rw - cgroup cgroup rw,cpu,cpuacct\n6 4 0:2 / /ram rw - cgroup cgroup rw,memory".into()),
        ("/cpu/p/app/cpu.cfs_quota_us","-1".into()),
        ("/cpu/p/cpu.cfs_quota_us","200000".into()),
        ("/cpu/p/cpu.cfs_period_us","50000".into()),
        ("/ram/m/app/memory.limit_in_bytes","9223372036854771712".into()),
        ("/ram/m/memory.limit_in_bytes",(10*GIB).to_string()),
        ("/ram/m/memory.usage_in_bytes",(6*GIB).to_string()),
    ]);
    assert_eq!(limits(&files), (4, 10 * GIB, 4 * GIB));
    files.insert("/ram/m/memory.stat", format!(
        "inactive_file 0\ntotal_mapped_file 0\ntotal_dirty 0\ntotal_writeback 0\ntotal_inactive_file {}", GIB
    ));
    assert_eq!(limits(&files), (4, 10 * GIB, 5 * GIB));
    files.remove("/cpu/p/cpu.cfs_period_us");
    assert_eq!(limits(&files).0, 0);
}

#[test]
fn model_cache_excludes_mapped_and_dirty_pages_and_rejects_inconsistent_stats() {
    let mut files = HashMap::from([
        ("/sys/fs/cgroup/memory.max", (5 * GIB).to_string()),
        ("/sys/fs/cgroup/memory.current", (4 * GIB).to_string()),
    ]);
    let clean = format!(
        "file_dirty {}\nfile_mapped {}\nfile_writeback {}\ninactive_file {}",
        GIB / 4,
        GIB / 2,
        GIB / 4,
        3 * GIB
    );
    let key = "/sys/fs/cgroup/memory.stat";
    files.insert(key, clean.clone());
    assert_eq!(limits(&files).2, 3 * GIB);
    for invalid in [
        "inactive_file 1234".to_owned(),
        clean.replace("file_dirty ", "file_dirty invalid "),
        clean.replace(&(3 * GIB).to_string(), &u64::MAX.to_string()),
        clean.replace(&(3 * GIB).to_string(), "123"),
        format!("{clean}\nfile_mapped 0"),
        format!("{clean} extra"),
    ] {
        files.insert(key, invalid);
        assert_eq!(limits(&files).2, GIB);
    }
    files.insert(key, clean);
    files.insert("/sys/fs/cgroup/memory.current", (6 * GIB).to_string());
    assert_eq!(limits(&files).2, 0);
}

#[test]
fn standard_mount_fallback_never_exceeds_host_capacity() {
    let mut files = HashMap::from([
        ("/proc/self/cgroup", "0::/app".into()),
        ("/sys/fs/cgroup/app/cpu.max", "max 100000".into()),
        ("/sys/fs/cgroup/app/memory.max", "max".into()),
    ]);
    assert_eq!(limits(&files), (16, 32 * GIB, 24 * GIB));
    files.insert("/sys/fs/cgroup/cpu.max", "500000 100000".into());
    assert_eq!(limits(&files).0, 5);
    files.extend([
        ("/proc/self/cgroup", "0::/".into()),
        (
            "/proc/self/mountinfo",
            "5 4 0:1 /container/group /limits rw - cgroup2 cgroup rw".into(),
        ),
        ("/limits/cpu.max", "3200000 100000".into()),
        ("/limits/memory.max", (64 * GIB).to_string()),
        ("/limits/memory.current", GIB.to_string()),
    ]);
    assert_eq!(limits(&files), (16, 32 * GIB, 24 * GIB));
    files.insert("/limits/cpu.max", "200000 100000".into());
    assert_eq!(limits(&files).0, 2);
}

#[test]
fn unreadable_limits_and_overcommit_never_increase_available_memory() {
    let mut files = HashMap::from([("/sys/fs/cgroup/memory.max", (4 * GIB).to_string())]);
    assert_eq!(limits(&files).2, 0);
    for usage in ["-1".to_owned(), "invalid".to_owned(), (5 * GIB).to_string()] {
        files.insert("/sys/fs/cgroup/memory.current", usage);
        assert_eq!(limits(&files).2, 0);
    }
    files.insert("/sys/fs/cgroup/memory.max", "bad".into());
    assert_eq!(limits(&files).2, 0);
    for quota in [
        "10000",
        "50000 0",
        "-1 100000",
        "invalid",
        "max -1",
        "1 2 3",
    ] {
        files.insert("/sys/fs/cgroup/cpu.max", quota.into());
        assert_eq!(limits(&files).0, 0);
    }
}
