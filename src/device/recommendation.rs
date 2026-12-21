//! Rank runnable pairs independently of the four slots in the setup carousel.
//! A recommendation is advice only. Changing the installed default is a setup action.
use super::Device;
use crate::catalog;
use serde_json::Value;

const ASR_MARGIN: f64 = 0.8;
const FIRST_MARGIN_MS: u64 = 3_600;
const FINAL_MARGIN_MS: u64 = 1_600;

pub(super) fn tight_recognition(sample: &Value) -> bool {
    sample["asr_ratio"]
        .as_f64()
        .is_some_and(|ratio| ratio >= ASR_MARGIN)
}

// Compare related Qwen checkpoints only within the same runtime. In particular
// a Whisper timing is not evidence about the speed of a Qwen recognizer.
fn same_or_larger_recognizer(candidate: &Value, sample: &Value) -> bool {
    let (Some(from), Some(to)) = (sample["qwen"].as_str(), candidate["qwen"].as_str()) else {
        return false;
    };
    from == to
        || matches!(
            (from, to),
            ("qwen06", "qwen17") | ("qwen06cpu", "qwen17cpu")
        )
}

fn translator_bytes(p: &Value) -> Option<u64> {
    p["mt_bytes"]
        .as_u64()
        .or_else(|| catalog::component_bytes(p["hy"].as_str()?))
}

pub(super) fn related_warning(candidate: &Value, profiles: &[Value]) -> Option<&'static str> {
    // A completed test of this exact pair is stronger evidence than an estimate
    // from its neighbors. Do not overwrite its own diagnosis.
    if !candidate["slow"].is_null() || candidate["failed"] == true {
        return None;
    }
    for sample in profiles {
        if sample["id"] == candidate["id"] || !same_or_larger_recognizer(candidate, sample) {
            continue;
        }
        if tight_recognition(sample) {
            return Some("내장 음성 검사에서 음성 인식이 느려 이 구성도 자막이 밀릴 수 있어요.");
        }
        if (Device::limited_sample(sample) || sample["failed"] == true)
            && let (Some(from), Some(to)) = (translator_bytes(sample), translator_bytes(candidate))
            && to >= from
        {
            return Some("더 가벼운 구성에서도 처리 속도가 부족하거나 실행 검사가 실패했어요.");
        }
    }
    None
}

pub(super) fn enough_disk(p: &Value, free: u64) -> bool {
    p["installed"] == true || p["required_bytes"].as_u64().is_some_and(|n| n <= free)
}

fn measured(p: &Value) -> bool {
    p["installed"] == true
        && p["suitability"] == "measured_good"
        && p["slow"] == false
        && p["final_ms"].is_u64()
        && p["first_ms"].is_u64()
        && p["asr_ratio"].as_f64().is_some_and(|r| r > 0.)
}

fn predicted_reason(id: &str, cpu_only: bool) -> &'static str {
    match id {
        "maximum" => "메모리와 처리 속도에 여유가 있어 7B 번역 모델을 8비트로 쓸 수 있어요.",
        "advanced" => "7B 번역 모델을 4비트로 사용해 메모리 부담을 줄여요.",
        "accurate" => "큰 음성 인식 모델을 쓸 만큼 메모리와 처리 속도에 여유가 있어요.",
        "efficient" => "1.7B로 음성을 인식하고 번역은 4비트로 처리해 메모리를 아껴요.",
        "balanced" if cpu_only => "CPU 부하를 줄이기 위해 작은 인식 모델과 8비트 번역을 함께 써요.",
        "balanced" => "음성 인식 부담을 낮추면서 번역은 8비트 정밀도를 유지해요.",
        _ => "기본 구성 중 메모리와 저장 공간을 가장 적게 써요.",
    }
}

fn measured_reason(p: &Value) -> String {
    format!(
        "샘플 음성이 끝나고 {} ms 뒤에 최종 번역이 나왔어요.",
        p["final_ms"]
    )
}

impl Device {
    // Keep 20% of the paced sample budget for longer turns and other applications.
    pub(crate) fn limited_sample(sample: &Value) -> bool {
        sample["slow"] == true
            || tight_recognition(sample)
            || sample["final_ms"]
                .as_u64()
                .is_some_and(|ms| ms >= FINAL_MARGIN_MS)
            || sample["first_ms"]
                .as_u64()
                .is_some_and(|ms| ms >= FIRST_MARGIN_MS)
    }

    pub fn annotate_related_profiles(profiles: &mut [Value]) {
        for i in 0..profiles.len() {
            if matches!(
                profiles[i]["suitability"].as_str(),
                Some("unsupported" | "possible_lag")
            ) {
                continue;
            }
            if let Some(reason) = related_warning(&profiles[i], profiles) {
                profiles[i]["suitability"] = "possible_lag".into();
                profiles[i]["suitability_reason"] = reason.into();
            }
        }
    }

    pub fn recommend(
        &self,
        profiles: &[Value],
        active: &str,
        slow: bool,
        free: u64,
    ) -> (String, String) {
        let none = |reason: &str| (String::new(), reason.to_owned());
        if let Some((_, reason)) = self.metal_issue() {
            return none(reason);
        }
        if let Some(warning) = self.resource_warning() {
            return none(warning);
        }
        let current = profiles.iter().find(|p| p["id"] == active);
        let recovery =
            slow || current.is_some_and(|p| Self::limited_sample(p) || p["failed"] == true);
        let mut short_on_disk = false;
        let eligible: Vec<_> = profiles
            .iter()
            .filter(|p| {
                let Some(id) = p["id"].as_str() else {
                    return false;
                };
                if p["available"] != true
                    || !catalog::is_profile(id)
                    || (recovery && id == active)
                    || (!catalog::PRESETS.contains(&id) && !measured(p))
                    || !matches!(
                        p["suitability"].as_str(),
                        Some("estimated_good" | "measured_good")
                    )
                    || Self::limited_sample(p)
                    || related_warning(p, profiles).is_some()
                {
                    return false;
                }
                // A previously successful test does not replace today's memory/load checks.
                if !matches!(
                    self.suitability(id, p).0,
                    "estimated_good" | "measured_good"
                ) {
                    return false;
                }
                if !enough_disk(p, free) {
                    short_on_disk = true;
                    return false;
                }
                true
            })
            .collect();
        let find = |id: &str| eligible.iter().copied().find(|p| p["id"] == id);
        let proven = eligible
            .iter()
            .copied()
            .filter(|p| measured(p))
            .min_by_key(|p| p["final_ms"].as_u64().unwrap_or(u64::MAX));
        if recovery {
            if let Some(p) = proven {
                return (
                    p["id"].as_str().unwrap_or_default().into(),
                    measured_reason(p),
                );
            }
            // When recognition was the bottleneck, related_warning excludes all
            // untested pairs with the same or a larger recognizer.
            let lighter: &[&str] = match active {
                "maximum" => &["advanced", "accurate", "efficient", "balanced", "light"],
                "advanced" => &["accurate", "efficient", "balanced", "light"],
                "accurate" => &["efficient", "balanced", "light"],
                "efficient" => &["light", "balanced"],
                "balanced" => &["light"],
                "light" => &[],
                _ if current.is_some_and(|p| p["hy"] == "hy18q4" && !tight_recognition(p)) => {
                    &["light"]
                }
                _ => &["balanced", "light"],
            };
            if let Some(id) = lighter.iter().copied().find(|id| {
                let Some(candidate) = find(id) else {
                    return false;
                };
                // If a complete local sample identifies a bottleneck, change
                // one stage. A measured alternative above can still win.
                let Some(source) = current.filter(|p| {
                    p["final_ms"].is_u64() && p["asr_ratio"].is_number() && Self::limited_sample(p)
                }) else {
                    return true;
                };
                if tight_recognition(source) {
                    return source["hy"] == candidate["hy"]
                        && source["qwen"] != candidate["qwen"]
                        && source["qwen"] != "wsmall";
                }
                source["qwen"] == candidate["qwen"]
                    && translator_bytes(candidate)
                        .zip(translator_bytes(source))
                        .is_some_and(|(to, from)| to < from)
            }) {
                return (
                    id.into(),
                    "최근 실행 검사 결과를 반영해 더 가벼운 구성을 권합니다.".into(),
                );
            }
        } else {
            // Prefer evidence from this device to a larger, untested pair.
            // Within each group keep the catalog's quality order.
            let mut presets = catalog::PRESETS
                .into_iter()
                .rev()
                .filter_map(|id| find(id).map(|p| (id, p)));
            if let Some((id, p)) = presets.clone().find(|(_, p)| measured(p)) {
                return (id.into(), measured_reason(p));
            }
            // Preserve an explicitly chosen, tested direct selection.
            if let Some(p) = find(active).filter(|p| measured(p)) {
                return (active.to_owned(), measured_reason(p));
            }
            // A short speed test is not an accuracy comparison. Keep a
            // non-selected custom pair as a fallback behind safe presets.
            if let Some((id, _)) = presets.next() {
                return (
                    id.into(),
                    format!("예상 추천 · {}", predicted_reason(id, self.cpu_only)),
                );
            }
            if let Some(p) = proven {
                return (
                    p["id"].as_str().unwrap_or_default().into(),
                    measured_reason(p),
                );
            }
        }
        if short_on_disk {
            none("실행 가능한 구성을 설치할 디스크 여유 공간이 부족합니다.")
        } else if recovery {
            none("다른 앱을 닫은 뒤 성능을 다시 측정하세요.")
        } else if self.cpu_only && self.cpu_observed() && self.cores < 4 {
            none("CPU 여유가 부족합니다. 다른 앱을 닫고 기기를 다시 분석하세요.")
        } else if self.available > 0
            && self.available < (if self.cpu_only { 7 } else { 3 }) * super::GIB
        {
            none("사용 가능한 메모리가 부족합니다. 다른 앱을 닫고 기기를 다시 분석하세요.")
        } else {
            none("기기 성능과 메모리 여유를 확인한 뒤 다시 분석하세요.")
        }
    }
}
