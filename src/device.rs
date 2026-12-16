//! Device observations stay local. Missing measurements never imply a fast device.
use crate::catalog;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default, Deserialize, Serialize, Debug)]
#[serde(default)]
pub(crate) struct Device {
    #[serde(skip)]
    cpu_only: bool,
    cpu: String,
    cores: u32,
    total: u64,
    available: u64,
    pressure: i32,
    #[serde(default = "unknown_load")]
    load: f64,
    hot: bool,
    gpu: String,
    budget: u64,
    bandwidth: f64,
    cpu_ns: u64,
}

const GIB: u64 = 1 << 30;

fn unknown_load() -> f64 {
    -1.0
}

impl Device {
    #[cfg(not(target_os = "macos"))]
    pub fn measure() -> Self {
        let output =
            crate::runtime_process::local_command(&crate::runtime_process::runtime_python())
                .args([
                    "-I",
                    "-X",
                    "utf8",
                    "-c",
                    include_str!("../support/device_probe.py"),
                ])
                .output()
                .ok()
                .filter(|o| o.status.success());
        Self::from_cpu_probe(output.as_ref().map_or(&[], |o| o.stdout.as_slice()))
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn from_cpu_probe(data: &[u8]) -> Self {
        let mut device: Self = serde_json::from_slice(data).unwrap_or_default();
        device.cpu_only = true;
        device
    }

    #[cfg(target_os = "macos")]
    pub fn measure() -> Self {
        unsafe extern "C" {
            fn ct_device(output: *mut u8, capacity: usize) -> usize;
        }
        let mut buf = [0; 4096];
        // The synchronous Swift probe borrows at most buf.len() writable bytes.
        let n = unsafe { ct_device(buf.as_mut_ptr(), buf.len()) };
        buf.get(..n)
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default()
    }
    pub fn summary(&self) -> String {
        if self.cpu_only && !self.cpu_observed() {
            return "CPU 추론 · 기기 성능 정보를 확인할 수 없습니다.".into();
        }
        let mut parts = vec![format!("{} · CPU {}코어", self.cpu, self.cores)];
        if self.total > 0 {
            parts.push(format!("메모리 {:.0}GB", self.total as f64 / GIB as f64));
        }
        if self.available > 0 {
            parts.push(format!(
                "약 {:.1}GB 사용 가능",
                self.available as f64 / GIB as f64
            ));
        }
        if !self.gpu.is_empty() {
            parts.push(format!("GPU {}", self.gpu));
        }
        if self.budget > 0 {
            parts.push(format!(
                "Metal 권장 한도 {:.1}GB",
                self.budget as f64 / GIB as f64
            ));
        }
        if self.budget > 0 && self.available > 0 {
            parts.push(format!(
                "GPU 공유 여유 추정 {:.1}GB",
                self.budget.min(self.available) as f64 / GIB as f64
            ));
        }
        if self.load >= 0. {
            parts.push(format!("CPU 부하 {:.0}%", self.load * 100.));
        }
        parts.join(" · ")
    }
    fn constrained(&self) -> bool {
        self.hot
            || self.load > 0.82
            || self.pressure >= 2
            || (self.available > 0 && self.available < 4 * GIB)
            || self.total < 12 * GIB
            || self.budget < 5 * GIB
    }
    // Q4 leaves roughly 1 GiB more headroom than Q8 with the same recognizer.
    fn fast_asr(&self, id: &str) -> bool {
        let reserve = if id == "efficient" { 6 } else { 7 };
        self.total >= 16 * GIB
            && self.available >= reserve * GIB
            && self.cores >= 8
            && self.budget >= 8 * GIB
            && self.bandwidth >= 30.
            && (1..=4_000_000).contains(&self.cpu_ns)
            && self.load >= 0.
            && self.load < 0.65
    }
    // OS-reported usable RAM can be slightly below the nominal DIMM size.
    // Round only for device grouping, never for checking spare memory.
    fn nominal_gib(&self) -> u64 {
        self.total.saturating_add(GIB / 2) / GIB
    }

    // Keep only a local cache discriminator. The CPU-only GPU description
    // includes live VRAM availability, which must not invalidate measurements.
    pub fn hardware_key(&self) -> String {
        let mut hash = DefaultHasher::new();
        (
            self.cpu_only,
            &self.cpu,
            self.cores,
            self.nominal_gib(),
            (!self.cpu_only).then_some(&self.gpu),
        )
            .hash(&mut hash);
        format!("{:016x}", hash.finish())
    }

    // Use stable hardware for the base tiers. Reserve one slot for a low-cost fallback.
    pub fn tiers(&self) -> Vec<&'static str> {
        let supports = |ram, metal, cores, cpu_cores| {
            self.nominal_gib() >= ram
                && if self.cpu_only {
                    self.cores >= cpu_cores
                } else {
                    !self.gpu.is_empty() && self.budget >= metal * GIB && self.cores >= cores
                }
        };
        let excluded = if supports(48u64, 32u64, 12, 16) {
            ["balanced", "efficient"]
        } else if supports(32, 20, 10, 12) {
            ["efficient", "maximum"]
        } else {
            ["advanced", "maximum"]
        };
        catalog::PRESETS
            .into_iter()
            .filter(|id| !excluded.contains(id))
            .take(4)
            .collect()
    }

    // Comparing the next tier must not make it eligible for recommendation.
    pub fn display_tiers(&self, recommended: &str, active: &str) -> Vec<&'static str> {
        let mut order = catalog::PRESETS.to_vec();
        if let Some(current) = catalog::ids().find(|id| *id == active && !order.contains(id)) {
            order.push(current);
        }
        let next = order
            .windows(2)
            .find(|pair| pair[0] == recommended)
            .map(|pair| pair[1]);
        let mut shown = Vec::with_capacity(4);
        let priorities = ["light", recommended, next.unwrap_or_default(), active];
        for id in priorities.into_iter().chain(self.tiers()) {
            if let Some(&known) = order.iter().find(|&&key| key == id)
                && !shown.contains(&known)
            {
                shown.push(known);
                if shown.len() == 4 {
                    break;
                }
            }
        }
        order.into_iter().filter(|id| shown.contains(id)).collect()
    }

    // Memory is shared on Metal. Do not add GPU and host headroom together.
    // These are provisional margins, not measured inference rates.
    fn large_translation_ready(&self, id: &str) -> bool {
        let (free, throughput) = match id {
            "advanced" => (14, 85.),
            "maximum" => (22, 150.),
            _ => return false,
        };
        !self.cpu_only
            && self.tiers().contains(&id)
            && self.fast_asr(id)
            && !self.constrained()
            && self.load < 0.50
            && self.available.min(self.budget) >= free * GIB
            && self.bandwidth >= throughput
    }

    fn cpu_observed(&self) -> bool {
        self.cores > 0
            && self.total > 0
            && self.available > 0
            && self.available <= self.total
            && (0.0..=1.0).contains(&self.load)
    }

    // Conservative planning margins for float32 ASR + Q4/Q8 translation,
    // including runtime buffers. Core count and spare RAM cannot predict latency.
    fn cpu_suitability(&self, id: &str) -> (&'static str, &'static str) {
        let (ram, cores) = match id {
            "light" => (7, 4),
            "balanced" => (9, 6),
            "efficient" => (13, 8),
            "accurate" => (15, 10),
            "advanced" => (20, 12),
            "maximum" => (26, 16),
            _ => return ("unknown", "이 구성의 성능을 추정할 정보가 없습니다."),
        };
        // Even the weights alone exceed this memory budget. Spare RAM and
        // transient load below the planning margins only warrant a warning.
        if self.total > 0 && self.total < Self::cpu_minimum(id) {
            return (
                "unsupported",
                "이 구성의 모델을 메모리에 올리기 어렵습니다. 더 작은 구성을 선택하세요.",
            );
        }
        if !self.cpu_observed() {
            return (
                "unknown",
                "기기 성능 정보가 부족합니다. 설치 후 내장 음성으로 확인하세요.",
            );
        }
        if self.available < ram * GIB || self.cores < cores || self.load >= 0.65 {
            return (
                "possible_lag",
                "CPU 또는 메모리 여유가 적어 자막이 밀릴 수 있습니다.",
            );
        }
        if matches!(id, "advanced" | "maximum") {
            return (
                "unknown",
                "CPU 전용 구성입니다. 내장 음성으로 번역 지연을 확인하세요.",
            );
        }
        (
            "estimated_good",
            "CPU와 메모리에 여유가 있습니다. 실제 지연은 내장 음성으로 확인하세요.",
        )
    }

    fn cpu_minimum(id: &str) -> u64 {
        match id {
            "light" => 5 * GIB,
            "balanced" => 6 * GIB,
            "efficient" => 11 * GIB,
            "accurate" => 12 * GIB,
            "advanced" => 16 * GIB,
            "maximum" => 21 * GIB,
            _ => u64::MAX,
        }
    }

    // Past latency cannot guarantee that the working set still fits.
    fn sample_has_headroom(&self, id: &str) -> bool {
        if !catalog::PRESETS.contains(&id) {
            return catalog::footprint(id).is_some_and(|bytes| {
                let usable = if self.cpu_only {
                    self.available
                } else {
                    self.available.min(self.budget)
                };
                usable >= bytes + 2 * GIB
            });
        }
        if self.cpu_only {
            return self.available >= Self::cpu_minimum(id);
        }
        let floor = match id {
            "light" => 3,
            "balanced" => 4,
            "efficient" | "accurate" => 5,
            "advanced" => 10,
            "maximum" => 14,
            _ => return false,
        };
        self.available.min(self.budget) >= floor * GIB
    }

    // Estimates use the same headroom bands as recommend(). Disk space only
    // affects installation, and a failed Metal probe can be temporary.
    pub fn suitability(&self, id: &str, measured: &Value) -> (&'static str, &'static str) {
        if !self.cpu_only && self.cpu.starts_with("Intel") {
            return (
                "unsupported",
                "이 구성은 Apple Silicon Mac에서만 실행됩니다.",
            );
        }
        if !self.cpu_only && self.gpu.is_empty() {
            return (
                "unknown",
                "Metal 연결을 확인할 수 없습니다. 기기를 다시 검사하세요.",
            );
        }
        if !catalog::PRESETS.contains(&id) {
            let Some(bytes) = catalog::footprint(id) else {
                return ("unknown", "모델 정보를 확인하세요.");
            };
            if self.total > 0 && bytes > self.total {
                return ("unsupported", "이 구성은 기기 메모리보다 큽니다.");
            }
            if measured["slow"].is_null() {
                return if self.available > 0 && !self.sample_has_headroom(id) {
                    ("possible_lag", "현재 메모리 여유가 적습니다.")
                } else {
                    ("unknown", "설치 후 이 기기에서 자막 속도를 확인합니다.")
                };
            }
        }
        if self.cpu_only && self.cpu_suitability(id).0 == "unsupported" {
            return self.cpu_suitability(id);
        }
        if let (Some(slow), Some(_)) = (measured["slow"].as_bool(), measured["final_ms"].as_u64()) {
            return if slow {
                (
                    "possible_lag",
                    "이 기기에서 내장 음성을 검사했을 때 자막이 밀렸습니다.",
                )
            } else if self.hot || self.pressure >= 2 || self.load > 0.82 {
                (
                    "possible_lag",
                    "샘플은 제때 처리했지만 지금은 시스템 부하가 높습니다.",
                )
            } else if !self.sample_has_headroom(id) {
                (
                    "possible_lag",
                    "이전 검사에서는 원활했지만 현재 메모리 여유가 부족합니다.",
                )
            } else if Self::limited_translation_margin(measured) {
                (
                    "possible_lag",
                    "샘플 검사에서 처리 여유가 적었습니다. 긴 발화에서는 자막이 밀릴 수 있습니다.",
                )
            } else {
                (
                    "measured_good",
                    "이 기기에서 내장 음성을 검사했을 때 자막이 제때 표시됐습니다.",
                )
            };
        }
        if self.cpu_only {
            return self.cpu_suitability(id);
        }
        if self.total == 0
            || self.available == 0
            || self.budget == 0
            || self.cores == 0
            || self.bandwidth <= 0.
            || self.cpu_ns == 0
            || !(0.0..=1.0).contains(&self.load)
        {
            return (
                "unknown",
                "기기 성능 정보가 부족합니다. 설치 후 내장 음성으로 확인하세요.",
            );
        }
        if self.hot || self.load > 0.82 || self.pressure >= 2 {
            return (
                "possible_lag",
                "현재 시스템 부하가 높아 자막이 밀릴 수 있습니다.",
            );
        }
        match id {
            "advanced" | "maximum" if self.large_translation_ready(id) => (
                "estimated_good",
                "메모리와 데이터 처리 속도에 여유가 있습니다. 설치 후 자막 지연을 확인합니다.",
            ),
            "advanced" | "maximum" => (
                "possible_lag",
                "큰 번역 모델을 사용하면 자막이 밀릴 수 있습니다.",
            ),
            "light" if self.available < 2 * GIB || self.budget < 2 * GIB => (
                "possible_lag",
                "작은 모델을 사용해도 현재 메모리 여유가 적어 자막이 밀릴 수 있습니다.",
            ),
            "light" => (
                "estimated_good",
                "작은 음성 인식·번역 모델을 처리할 메모리 여유가 있습니다.",
            ),
            "balanced" | "efficient" | "accurate" if self.constrained() => (
                "possible_lag",
                "큰 모델을 처리할 메모리 여유가 적어 자막이 밀릴 수 있습니다.",
            ),
            "balanced" => (
                "estimated_good",
                "작은 음성 인식 모델과 큰 번역 모델을 함께 처리할 여유가 있습니다.",
            ),
            "efficient" | "accurate" if self.fast_asr(id) => (
                "estimated_good",
                "큰 음성 인식 모델을 처리할 속도와 메모리 여유가 있습니다.",
            ),
            "efficient" | "accurate" => (
                "possible_lag",
                "큰 음성 인식 모델을 사용하면 실시간 처리가 늦어질 수 있습니다.",
            ),
            _ => ("unknown", "이 구성의 성능을 추정할 정보가 없습니다."),
        }
    }
    // Propagate only a confirmed recognition bottleneck. A slow translation
    // does not disqualify other profiles sharing the same speech recognizer.
    fn shared_asr_slow(profile: &Value, profiles: &[Value]) -> bool {
        profile["slow"] != false
            && profile["qwen"].is_string()
            && profiles.iter().any(|other| {
                other["qwen"] == profile["qwen"]
                    && other["slow"] == true
                    && other["asr_ratio"].as_f64().is_some_and(|r| r >= 1.)
            })
    }

    // Leave 20% of the paced sample's latency budget when proposing a
    // larger, untested translator. A passing result still stands for itself.
    fn limited_translation_margin(profile: &Value) -> bool {
        profile["slow"] == true
            || profile["asr_ratio"]
                .as_f64()
                .is_some_and(|ratio| ratio >= 0.8)
            || profile["final_ms"].as_u64().is_some_and(|ms| ms >= 1600)
            || profile["first_ms"].as_u64().is_some_and(|ms| ms >= 3600)
    }

    fn larger_translation_risk(id: &str, profiles: &[Value]) -> bool {
        matches!(id, "advanced" | "maximum")
            && profiles.iter().any(|p| {
                (matches!(p["id"].as_str(), Some("efficient" | "accurate"))
                    || (id == "maximum" && p["id"] == "advanced"))
                    && Self::limited_translation_margin(p)
            })
    }

    pub fn annotate_related_profiles(profiles: &mut [Value]) {
        for i in 0..profiles.len() {
            let profile = &profiles[i];
            if !profile["slow"].is_null() || profile["suitability"] == "unsupported" {
                continue;
            }
            let reason = if Self::shared_asr_slow(profile, profiles) {
                "같은 음성 인식 모델을 사용하는 다른 구성에서 인식이 늦었습니다."
            } else if Self::larger_translation_risk(
                profile["id"].as_str().unwrap_or_default(),
                profiles,
            ) {
                "작은 번역 모델에서도 처리 여유가 적어 자막이 밀릴 수 있습니다."
            } else {
                continue;
            };
            profiles[i]["suitability"] = Value::from("possible_lag");
            profiles[i]["suitability_reason"] = Value::from(reason);
        }
    }

    pub fn recommend(
        &self,
        profiles: &[Value],
        active: &str,
        slow: bool,
        free: u64,
    ) -> (String, String) {
        let tiers = self.tiers();
        let find = |id: &str| profiles.iter().find(|p| p["id"] == id);
        let measured =
            |id: &str| find(id).is_some_and(|p| p["slow"] == false && p["installed"] == true);
        let eligible = |id: &str| {
            find(id).is_some_and(|p| {
                let offered = tiers.contains(&id)
                    || id == "balanced"
                    || (p["installed"] == true && (id == active || measured(id)));
                offered
                    && catalog::is_profile(id)
                    && p["available"] == true
                    && p["slow"] != true
                    && !Self::shared_asr_slow(p, profiles)
                    && matches!(
                        p["suitability"].as_str(),
                        Some("estimated_good" | "measured_good")
                    )
                    && (p["installed"] == true
                        || p["required_bytes"].as_u64().is_some_and(|n| n <= free))
            })
        };
        if !self.cpu_only && (self.gpu.is_empty() || self.cpu.starts_with("Intel")) {
            return (
                String::new(),
                "Apple Silicon과 Metal 연결을 확인한 뒤 다시 검사하세요.".into(),
            );
        }
        if slow {
            // When ASR itself cannot keep up, reducing only translation size will not help.
            let asr_slow = find(active)
                .and_then(|p| p["asr_ratio"].as_f64())
                .is_some_and(|r| r >= 1.);
            let lighter: &[&str] = match active {
                "maximum" | "advanced" | "accurate" if asr_slow => &["balanced", "light"],
                "maximum" => &["advanced", "accurate", "balanced", "light"],
                "advanced" => &["accurate", "balanced", "light"],
                "accurate" => &["balanced", "efficient", "light"],
                "efficient" | "balanced" => &["light"],
                _ if !catalog::PRESETS.contains(&active) => &["accurate", "balanced", "light"],
                _ => &[],
            };
            if let Some(id) = lighter
                .iter()
                .copied()
                .find(|id| eligible(id) && measured(id))
            {
                return (
                    id.into(),
                    "이 기기의 샘플 검사에서 지연이 적었던 구성입니다.".into(),
                );
            }
            if let Some(id) = lighter.iter().copied().find(|id| {
                eligible(id)
                    && (!matches!(*id, "advanced" | "maximum") || self.large_translation_ready(id))
            }) {
                return (
                    id.into(),
                    "샘플에서 자막이 밀렸습니다. 더 가벼운 구성으로 바꿔 보세요.".into(),
                );
            }
            return (
                String::new(),
                "다른 앱을 닫은 뒤 성능을 다시 측정하세요.".into(),
            );
        }

        let constrained = if self.cpu_only {
            self.cpu_suitability("balanced").0 != "estimated_good"
        } else {
            self.constrained()
        };
        let predicted = |id: &str| match id {
            "light" => true,
            "balanced" => !constrained,
            "efficient" | "accurate" => !self.cpu_only && self.fast_asr(id) && !constrained,
            "advanced" | "maximum" => {
                self.large_translation_ready(id) && !Self::larger_translation_risk(id, profiles)
            }
            _ => false,
        };
        // Offer a larger eligible option without switching the active model.
        // Under pressure prefer the current installation or the lightest tier.
        for id in catalog::PRESETS.into_iter().rev() {
            if !eligible(id) {
                continue;
            }
            let current = active == id && find(id).is_some_and(|p| p["installed"] == true);
            if current && !measured(id) && (!constrained || id == "light") {
                return (
                    id.into(),
                    "이미 설치된 구성을 내려받지 않고 사용할 수 있습니다.".into(),
                );
            }
            if measured(id) && (!constrained || current) {
                return (
                    id.into(),
                    "이 기기에서 내장 음성을 번역했을 때 자막이 밀리지 않았습니다.".into(),
                );
            }
            if !predicted(id) {
                continue;
            }
            let reason = match id {
                "maximum" => {
                    "처리 속도와 메모리에 여유가 있어 번역 정밀도가 가장 높은 구성을 권합니다."
                }
                "advanced" => {
                    "큰 번역 모델을 쓸 수 있어요. 자막 속도를 위해 메모리 부담을 낮췄어요."
                }
                "accurate" => "처리 속도와 메모리에 여유가 있어 더 큰 음성 인식 모델을 권합니다.",
                "efficient" => {
                    "큰 음성 인식 모델을 쓰고 번역 모델을 가볍게 해 메모리 여유를 남깁니다."
                }
                "balanced" => "음성 인식 부담을 줄이면서 번역 정밀도를 유지하는 구성입니다.",
                _ => "현재 사용할 수 있는 자원에 맞춰 가장 가벼운 구성을 권합니다.",
            };
            return (id.into(), format!("예상 추천 · {reason}"));
        }
        if eligible(active) && find(active).is_some_and(|p| p["installed"] == true) {
            return (
                active.into(),
                "다른 앱을 닫고 기존 구성의 속도를 다시 측정하세요.".into(),
            );
        }
        (
            String::new(),
            "저장 공간이나 시스템 부하를 확인한 뒤 다시 검사하세요.".into(),
        )
    }
}

#[cfg(test)]
#[path = "tests/device.rs"]
mod tests;
