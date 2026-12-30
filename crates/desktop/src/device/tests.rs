use super::*;

#[test]
fn windows_affinity_caps_only_when_physical_cores_are_excluded() {
    let masks = [0x03, 0x0c, 0x30, 0xc0];
    let limit = |allowed| affinity_limits(allowed, 0xff, &masks);
    assert_eq!(limit(0xff), None);
    assert_eq!(limit(0x55), None); // One logical CPU on each physical core.
    for (allowed, threads) in [(0x03, 1), (0x0f, 2), (0x19, 3)] {
        assert_eq!(
            limit(allowed),
            Some(InferenceLimits {
                threads: Some(threads),
                share_turns: false
            })
        );
    }
    assert_eq!(limit(0), None);
    assert_eq!(limit(0x101), None);
    assert_eq!(affinity_limits(1, 0xff, &masks[..3]), None);
    assert_eq!(affinity_limits(1, 0xff, &[0x03, 0xfe]), None);
    assert_eq!(affinity_limits(1, 0xff, &[0xff, 0]), None);
}

#[test]
fn sample_uses_only_allowed_threads_and_counts_physical_cores() {
    let allowed = 0b0111_0011usize;
    assert_eq!(physical_mask(allowed, [0b11, 0b110000, 0b11000000]), 3);
    assert_eq!(physical_mask(allowed, [0b11]), 0);
    let first = (0..8)
        .map(|cpu| {
            (
                cpu,
                Time {
                    total: 200,
                    idle: 100,
                },
            )
        })
        .collect();
    let last = (0..8)
        .map(|cpu| {
            (
                cpu,
                Time {
                    total: 300,
                    idle: if matches!(cpu, 0 | 1 | 4 | 5) {
                        100
                    } else {
                        200
                    },
                },
            )
        })
        .collect();
    assert_eq!(
        load(&first, &last, (0..8).filter(|id| (1 << id) & allowed != 0)),
        Some(0.8)
    );
    assert!(load(&first, &last, []).is_none());
    assert!(load(&first, &last, [1, 8]).is_none());
    assert!(load(&first, &first, [1]).is_none());
    assert!(load(&last, &first, [0]).is_none());
    let invalid = Times::from([(
        0,
        Time {
            total: 210,
            idle: 150,
        },
    )]);
    assert!(load(&first, &invalid, [0]).is_none());
}

#[test]
fn vram_label_is_advisory_and_malformed_output_is_ignored() {
    assert_eq!(
        gpu_label("GPU, 1, 3072\r\nGPU, 2, 4096").unwrap(),
        "GPU, 1 (VRAM 여유 3.0 GiB)"
    );
    assert_eq!(
        gpu_label("NVIDIA GeForce MX250, 1536").unwrap(),
        "NVIDIA GeForce MX250 (VRAM 여유 1.5 GiB)"
    );
    for value in ["", "invalid", "name, -10", "card, N/A"] {
        assert!(gpu_label(value).is_none());
    }
    assert!(graphics(Path::new("nvidia-smi")).is_none());
}
