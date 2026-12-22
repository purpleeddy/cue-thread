//! Device observations stay local. Missing measurements never imply a fast device.
use crate::catalog;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

#[cfg_attr(test, derive(Clone))]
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

pub(crate) const CONTENT_WARNING: &str =
    "샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교해 보세요.";
const GIB: u64 = 1 << 30;

mod recommendation;
mod trials;

struct CpuBudget {
    minimum: u64,
    measured: u64,
    estimated: u64,
    cores: u32,
}

impl CpuBudget {
    const LIGHT: Self = Self {
        minimum: 5 * GIB,
        measured: 7 * GIB,
        estimated: 7 * GIB,
        cores: 4,
    };

    fn for_profile(id: &str) -> Option<Self> {
        // Total RAM required to run, free RAM after a successful test, free RAM
        // before a test, and physical cores. A 6 GiB limit throttled even Q4.
        let (minimum, measured, estimated, cores) = match id {
            "light" => return Some(Self::LIGHT),
            "balanced" => (6, 8, 9, 6),
            "efficient" => (11, 12, 13, 8),
            "accurate" => (12, 13, 15, 10),
            "advanced" => (16, 16, 20, 12),
            "maximum" => (21, 21, 26, 16),
            _ => return None,
        };
        Some(Self {
            minimum: minimum * GIB,
            measured: measured * GIB,
            estimated: estimated * GIB,
            cores,
        })
    }
}

fn unknown_load() -> f64 {
    -1.0
}

impl Device {
    #[cfg(not(target_os = "macos"))]
    pub fn measure() -> Self {
        let observed = cue_desktop::measure();
        Self {
            cpu_only: true,
            cpu: observed.cpu,
            cores: observed.cores,
            total: observed.total,
            available: observed.available,
            load: observed.load,
            gpu: observed.gpu,
            ..Self::default()
        }
    }

    #[cfg(test)]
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
    fn memory_label(&self) -> String {
        format!("메모리 {:.0}GB", self.total as f64 / GIB as f64)
    }

    fn available_label(&self) -> String {
        format!("약 {:.1}GB 사용 가능", self.available as f64 / GIB as f64)
    }

    // Keep the short setup header independent of the localized diagnostic line.
    pub fn overview(&self) -> String {
        if self.cpu_only && !self.cpu_observed() {
            return "CPU 추론 · 기기 정보 확인 필요".into();
        }
        if self.cpu.is_empty() && self.cores == 0 {
            return "기기 정보 확인 필요".into();
        }
        let mut parts = vec![self.cpu.clone()];
        if self.total > 0 {
            parts.push(self.memory_label());
        }
        let mut header = parts.join(" · ");
        if self.available > 0 && self.available <= self.total {
            header.push('\n');
            header.push_str(&self.available_label());
        }
        header
    }

    pub fn summary(&self) -> String {
        if self.cpu_only && !self.cpu_observed() {
            return "CPU 추론 · 기기 성능 정보를 확인할 수 없습니다.".into();
        }
        if self.cpu.is_empty() && self.cores == 0 {
            return "기기 정보를 확인할 수 없습니다. ‘기기 다시 분석’을 누르세요.".into();
        }
        let mut parts = vec![format!("{} · CPU {}코어", self.cpu, self.cores)];
        if self.total > 0 {
            parts.push(self.memory_label());
        }
        if self.available > 0 {
            parts.push(self.available_label());
        }
        if !self.gpu.is_empty() {
            parts.push(format!("GPU {}", self.gpu));
        }
        if !self.cpu_only && self.budget > 0 {
            parts.push(format!(
                "Metal 권장 한도 {:.1}GB",
                self.budget as f64 / GIB as f64
            ));
            if self.available > 0 {
                parts.push(format!(
                    "GPU 공유 여유 추정 {:.1}GB",
                    self.budget.min(self.available) as f64 / GIB as f64
                ));
            }
        }
        if self.load >= 0. {
            parts.push(format!("CPU 부하 {:.0}%", self.load * 100.));
        }
        if self.pressure >= 2 {
            parts.push("메모리 압력 높음".into());
        }
        if self.hot {
            parts.push("기기 온도 높음".into());
        }
        parts.join(" · ")
    }
    fn resource_warning(&self) -> Option<&'static str> {
        if self.hot {
            Some("기기 온도가 높습니다. 기기가 식은 뒤 다시 분석하세요.")
        } else if self.pressure >= 2 {
            Some("메모리 압력이 높습니다. 메모리를 많이 쓰는 앱을 닫고 다시 분석하세요.")
        } else if (self.cpu_only && self.load >= 0.65) || self.load > 0.82 {
            Some("CPU 부하가 높습니다. 다른 작업을 마친 뒤 다시 분석하세요.")
        } else {
            None
        }
    }
    fn constrained(&self) -> bool {
        (self.available > 0 && self.available < 4 * GIB)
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

    fn supports_large(&self, id: &str) -> bool {
        let (ram, metal, cores, cpu_cores) = match id {
            "advanced" => (32, 20, 10, 12),
            "maximum" => (48, 32, 12, 16),
            _ => return false,
        };
        self.nominal_gib() >= ram
            && if self.cpu_only {
                self.cores >= cpu_cores
            } else {
                !self.gpu.is_empty() && self.budget >= metal * GIB && self.cores >= cores
            }
    }

    // Screen space limits comparisons, never the pool of recommendation candidates.
    pub fn tiers(&self) -> Vec<&'static str> {
        let excluded = if self.supports_large("maximum") {
            ["balanced", "efficient"]
        } else if self.supports_large("advanced") {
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

    pub fn display_tiers(&self, recommended: &str, active: &str) -> Vec<&'static str> {
        Self::comparison_tiers(self.tiers(), recommended, active)
    }

    // A quick switch can change the current pair after the device was measured.
    pub fn comparison_tiers<'a>(
        defaults: impl IntoIterator<Item = &'a str>,
        recommended: &'a str,
        active: &'a str,
    ) -> Vec<&'static str> {
        let mut order = catalog::PRESETS.to_vec();
        for id in catalog::ids() {
            if (id == active || id == recommended) && !order.contains(&id) {
                order.push(id);
            }
        }

        // Keep the recommendation third when there are presets on both sides
        // of it and at least two lighter choices. The active pair takes the
        // place of the alternative on its own side.
        let lower = match recommended {
            "efficient" | "accurate" => "balanced",
            "advanced" => "accurate",
            _ => "",
        };
        let rank = catalog::PRESETS.iter().position(|&id| id == recommended);
        let next = rank.and_then(|i| catalog::PRESETS.get(i + 1)).copied();
        let mut alternatives = [lower, next.unwrap_or_default()];
        if active != "light" && rank.is_some_and(|i| catalog::PRESETS[..i].contains(&active)) {
            alternatives.reverse();
        }

        let mut shown = Vec::with_capacity(4);
        let priorities = ["light", recommended, active];
        for id in priorities
            .into_iter()
            .chain(alternatives)
            .chain(defaults)
            .chain(catalog::PRESETS)
        {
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
            && self.supports_large(id)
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

    // The preset budgets include runtime buffers. Core count and spare RAM
    // cannot predict latency.
    fn cpu_suitability(&self, id: &str) -> (&'static str, &'static str) {
        let Some(budget) = CpuBudget::for_profile(id) else {
            return ("unknown", "이 구성의 성능을 추정할 정보가 없습니다.");
        };
        // Reject a permanently insufficient machine separately from transient load.
        if self.total > 0 && self.total < budget.minimum {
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
        if let Some(warning) = self.resource_warning() {
            return ("possible_lag", warning);
        }
        if self.available < budget.estimated || self.cores < budget.cores {
            return (
                "possible_lag",
                "CPU 또는 메모리 여유가 적어 자막이 밀릴 수 있습니다.",
            );
        }
        if !matches!(id, "light" | "balanced") {
            return (
                "unknown",
                "CPU로 큰 모델을 실행할 때는 내장 음성으로 자막 지연을 먼저 확인하세요.",
            );
        }
        (
            "estimated_good",
            "CPU와 메모리에 여유가 있습니다. 실제 지연은 내장 음성으로 확인하세요.",
        )
    }

    // Direct selections need 2 GiB for translation buffers and other work
    // beyond the model files and any ASR-specific reserve in runtime_bytes.
    fn direct_headroom(&self, bytes: u64) -> bool {
        let usable = if self.cpu_only {
            self.available
        } else {
            self.available.min(self.budget)
        };
        usable.saturating_sub(2 * GIB) >= bytes
    }

    // Past latency cannot guarantee that the working set still fits.
    fn sample_has_headroom(&self, id: &str) -> bool {
        if !catalog::PRESETS.contains(&id) {
            return catalog::footprint(id).is_some_and(|bytes| self.direct_headroom(bytes));
        }
        if self.cpu_only {
            return CpuBudget::for_profile(id)
                .is_some_and(|budget| self.available >= budget.measured);
        }
        let floor = match id {
            "light" => 3,
            "balanced" => 4,
            "efficient" => 5,
            "accurate" => 6,
            "advanced" => 10,
            "maximum" => 14,
            _ => return false,
        };
        self.available.min(self.budget) >= floor * GIB
    }

    // On a larger unified-memory Mac, the free + inactive page estimate can
    // fluctuate by a GiB while memory pressure stays normal. Allow only an
    // installed, fully measured 1.7B + 1.8B Q8 pair into this narrow band.
    fn measured_reserve(&self, id: &str, sample: &Value) -> bool {
        !self.cpu_only
            && id == "accurate"
            && self.nominal_gib() >= 24
            && self.cores >= 8
            && self.budget >= 8 * GIB
            && self.pressure == 1
            && self.load < 0.65
            && self.available >= 5 * GIB
            && sample["installed"] == true
            && sample["asr_ratio"].as_f64().is_some_and(|ratio| ratio > 0.)
            && sample["first_ms"].as_u64().is_some_and(|ms| ms > 0)
            && sample["final_ms"].as_u64().is_some_and(|ms| ms > 0)
    }

    pub fn assess_profile(&self, profile: &mut Value) {
        let id = profile["id"].as_str().unwrap_or_default();
        let (grade, reason) = self.suitability(id, profile);
        let (grade, reason) = match (grade, profile["usage_warning"].as_str()) {
            ("unsupported", _) => (grade, reason),
            (_, Some("recognition")) => ("possible_lag", "최근 사용 시 음성 인식이 늦었습니다."),
            (_, Some("translation")) => ("possible_lag", "최근 사용 시 번역이 늦었습니다."),
            _ => (grade, reason),
        };
        // An earlier successful measurement and current load are separate
        // observations. A warning must disappear on the next healthy scan.
        let warning = if grade != "measured_good" || self.cpu_only {
            None
        } else if !self.sample_has_headroom(id) {
            Some("지금은 메모리 여유가 적어요.")
        } else if (matches!(id, "advanced" | "maximum") && self.load >= 0.50)
            || (matches!(id, "efficient" | "accurate") && self.load >= 0.65)
        {
            Some("지금은 CPU 부하가 높아요.")
        } else {
            None
        };
        profile["suitability"] = grade.into();
        profile["suitability_reason"] = reason.into();
        profile["load_warning"] = warning.into();
    }

    fn metal_issue(&self) -> Option<(&'static str, &'static str)> {
        if self.cpu_only {
            None
        } else if self.cpu.starts_with("Intel") {
            Some((
                "unsupported",
                "이 구성은 Apple Silicon이 탑재된 Mac에서만 실행됩니다.",
            ))
        } else if self.gpu.is_empty() {
            Some((
                "unknown",
                "Metal 지원 여부를 확인하지 못했습니다. ‘기기 다시 분석’을 누르세요.",
            ))
        } else {
            None
        }
    }

    // Estimates use the same headroom bands as recommend(). Disk space only
    // affects installation, and a failed Metal probe can be temporary.
    pub fn suitability(&self, id: &str, measured: &Value) -> (&'static str, &'static str) {
        if let Some(issue) = self.metal_issue() {
            return issue;
        }
        if measured["needs_review"] == true {
            return (
                "unknown",
                "샘플 번역을 확인하지 못했습니다. 다시 검사해 주세요.",
            );
        }
        if measured["content_warning"] == true {
            return ("content_warning", CONTENT_WARNING);
        }
        if measured["failed"] == true {
            return (
                "unknown",
                "최근 실행 검사에 실패했습니다. 설치를 확인한 뒤 성능을 다시 측정하세요.",
            );
        }
        // A clean single-input check cannot relax the requirements for a
        // second audio stream or speaker identification without live evidence.
        let supporting_only =
            measured["evidence"] == "estimated" && !Self::limited_sample(measured);
        if !catalog::PRESETS.contains(&id) {
            let Some(bytes) = catalog::footprint(id) else {
                return ("unknown", "모델 정보를 확인하세요.");
            };
            if self.total > 0 && bytes > self.total {
                return ("unsupported", "이 구성은 기기 메모리보다 큽니다.");
            }
            if supporting_only || measured["slow"].is_null() {
                if let Some(warning) = self.resource_warning() {
                    return ("possible_lag", warning);
                }
                return if self.available > 0 && !self.direct_headroom(bytes) {
                    ("possible_lag", "현재 메모리 여유가 적습니다.")
                } else {
                    ("unknown", "설치 후 이 기기에서 자막 속도를 확인합니다.")
                };
            }
        }
        if self.cpu_only {
            let grade = self.cpu_suitability(id);
            if grade.0 == "unsupported" || !self.cpu_observed() {
                return grade;
            }
        } else if self.total == 0
            || self.available == 0
            || self.available > self.total
            || self.budget == 0
            || self.cores == 0
            || !(0.0..=1.0).contains(&self.load)
        {
            return (
                "unknown",
                "기기 성능 정보가 부족합니다. 기기를 다시 분석하세요.",
            );
        }
        if !supporting_only
            && let (Some(slow), Some(_)) =
                (measured["slow"].as_bool(), measured["final_ms"].as_u64())
        {
            return if slow {
                (
                    "possible_lag",
                    "이 기기에서 내장 음성을 검사했을 때 자막이 밀렸습니다.",
                )
            } else if let Some(warning) = self.resource_warning() {
                ("possible_lag", warning)
            } else if Self::limited_sample(measured) {
                (
                    "possible_lag",
                    "샘플 검사에서 처리 여유가 적었습니다. 긴 발화에서는 자막이 밀릴 수 있습니다.",
                )
            } else if !self.sample_has_headroom(id) && !self.measured_reserve(id, measured) {
                (
                    "possible_lag",
                    "이전 검사에서는 원활했지만 현재 메모리 여유가 부족합니다.",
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
        if self.bandwidth <= 0. || self.cpu_ns == 0 {
            return (
                "unknown",
                "기기 성능 정보가 부족합니다. 설치 후 내장 음성으로 확인하세요.",
            );
        }
        if let Some(warning) = self.resource_warning() {
            return ("possible_lag", warning);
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
            "light" if !self.sample_has_headroom(id) => (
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
}

#[cfg(test)]
#[path = "tests/device.rs"]
mod tests;
