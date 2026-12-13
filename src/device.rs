//! Device observations stay local. Missing measurements never imply a fast device.
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
        let output = crate::models::local_command(&crate::models::runtime_python())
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
        let n = unsafe { ct_device(buf.as_mut_ptr(), buf.len()) };
        serde_json::from_slice(&buf[..n]).unwrap_or_default()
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
    fn fast(&self) -> bool {
        self.total >= 16 * GIB
            && self.available >= 7 * GIB
            && self.cores >= 8
            && self.budget >= 8 * GIB
            && self.bandwidth >= 30.
            && (1..=4_000_000).contains(&self.cpu_ns)
            && self.load >= 0.
            && self.load < 0.65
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
            _ => return ("unknown", "이 구성의 성능을 추정할 정보가 없습니다."),
        };
        // Even the weights alone exceed this memory budget. Spare RAM and
        // transient load below the planning margins only warrant a warning.
        let minimum = match id {
            "light" => 5,
            "balanced" => 6,
            "efficient" => 11,
            _ => 12,
        };
        if self.total > 0 && self.total < minimum * GIB {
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
        (
            "estimated_good",
            "CPU와 메모리에 여유가 있습니다. 실제 지연은 내장 음성으로 확인하세요.",
        )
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
        if let (Some(slow), Some(_)) = (measured["slow"].as_bool(), measured["final_ms"].as_u64()) {
            return if slow {
                (
                    "possible_lag",
                    "이 기기에서 내장 음성을 검사했을 때 자막이 밀렸습니다.",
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
            "efficient" | "accurate" if self.fast() => (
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
    pub fn recommend(
        &self,
        profiles: &[Value],
        active: &str,
        slow: bool,
        free: u64,
    ) -> (String, String) {
        let eligible = |id: &str| {
            profiles.iter().any(|p| {
                p["id"] == id
                    && p["available"] == true
                    && p["suitability"] != "unsupported"
                    && (p["installed"] == true
                        || p["required_bytes"].as_u64().is_some_and(|n| n <= free))
            })
        };
        if !self.cpu_only && self.gpu.is_empty() {
            return (String::new(),"Metal 그래픽 장치에 연결할 수 없습니다. 이 Mac에서 앱을 다시 열고 기기를 재검사하세요.".into());
        }
        if !slow
            && eligible(active)
            && !active.is_empty()
            && profiles
                .iter()
                .any(|p| p["id"] == active && p["installed"] == true)
        {
            return (
                active.into(),
                "이미 설치된 구성을 내려받지 않고 사용할 수 있습니다.".into(),
            );
        }
        if slow {
            // Only recommend a lighter configuration. Never promote a heavier
            // untested option just because the lightest one also fell behind.
            let lighter: &[&str] = match active {
                "accurate" => &["balanced", "efficient", "light"],
                "efficient" | "balanced" => &["light"],
                _ => &[],
            };
            let acceptable = |id: &&str| {
                eligible(id) && profiles.iter().any(|p| p["id"] == *id && p["slow"] != true)
            };
            if let Some(id) = lighter.iter().filter(|id| acceptable(id)).find(|id| {
                profiles
                    .iter()
                    .any(|p| p["id"] == **id && p["installed"] == true && p["slow"] == false)
            }) {
                return (
                    id.to_string(),
                    "이 기기의 샘플 검사에서 지연이 적었던 구성입니다.".into(),
                );
            }
            if let Some(id) = lighter.iter().find(|id| acceptable(id)) {
                return (
                    id.to_string(),
                    "샘플에서 자막이 밀렸습니다. 더 가벼운 구성으로 바꿔 보세요.".into(),
                );
            }
            return (
                active.into(),
                "다른 앱을 닫은 뒤 성능을 다시 측정하세요.".into(),
            );
        }
        let (order, reason) = if self.cpu_only {
            // Start with 0.6B until an actual sample validates the larger ASR.
            if self.cpu_suitability("balanced").0 == "estimated_good" {
                (
                    ["balanced", "light", "efficient", "accurate"],
                    "CPU 부담을 줄이면서 번역 품질을 유지하는 구성입니다.",
                )
            } else {
                (
                    ["light", "balanced", "efficient", "accurate"],
                    "CPU와 메모리 부담이 가장 작은 구성입니다. 설치 후 내장 음성으로 지연을 확인하세요.",
                )
            }
        } else if self.constrained() {
            (
                ["light", "balanced", "efficient", "accurate"],
                "현재 사용할 수 있는 자원에 맞춰 메모리 부담이 작은 구성을 권합니다.",
            )
        } else if self.fast() {
            (
                ["accurate", "efficient", "balanced", "light"],
                "처리 속도와 메모리에 여유가 있어 더 큰 음성 인식 모델을 권합니다.",
            )
        } else {
            (
                ["balanced", "light", "efficient", "accurate"],
                "음성 인식 부담을 줄이면서 번역 품질을 유지하는 구성입니다.",
            )
        };
        if let Some(id) = order.into_iter().find(|id| eligible(id)) {
            let why = if id != order[0] {
                "남은 저장 공간과 설치 상태에 맞춰 선택했습니다."
            } else {
                reason
            };
            (id.into(), format!("예상 추천 · {why}"))
        } else {
            (
                String::new(),
                "저장 공간이나 시스템 부하를 확인한 뒤 다시 검사하세요.".into(),
            )
        }
    }
}

#[cfg(test)]
#[path = "tests/device.rs"]
mod tests;
