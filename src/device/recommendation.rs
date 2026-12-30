//! Rank system presets and check current readiness independently of the four visible slots.
//! A recommendation is advice only. Changing the installed default is a setup action.
use super::{CpuBudget, Device, GIB, trials};
use crate::catalog;
use serde_json::Value;

const ASR_MARGIN: f64 = 0.8;
const FIRST_MARGIN_MS: u64 = 3_600;
const FINAL_MARGIN_MS: u64 = 1_600;

pub(super) fn tight_recognition(sample: &Value) -> bool {
    sample["usage_warning"] == "recognition"
        || sample["peak_final_asr_ms"]
            .as_u64()
            .or_else(|| sample["final_asr_ms"].as_u64())
            .is_some_and(|ms| ms >= FINAL_MARGIN_MS)
        || sample["source_ms"]
            .as_u64()
            .is_some_and(|ms| ms >= FIRST_MARGIN_MS)
        || sample["asr_ratio"]
            .as_f64()
            .is_some_and(|ratio| ratio >= ASR_MARGIN)
}

// If the first translatable phrase was late, a smaller translator may not help.
pub(super) fn delayed_input(sample: &Value) -> bool {
    sample["request_ms"]
        .as_u64()
        .is_some_and(|ms| ms >= FIRST_MARGIN_MS)
        && !tight_recognition(sample)
        && sample["usage_warning"] != "translation"
        && sample["final_ms"]
            .as_u64()
            .is_none_or(|ms| ms < FINAL_MARGIN_MS)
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
    if (!candidate["slow"].is_null() && candidate["evidence"] != "estimated")
        || candidate["failed"] == true
        || candidate["needs_review"] == true
    {
        return None;
    }
    for sample in profiles {
        if sample["id"] == candidate["id"]
            || sample["needs_review"] == true
            || !same_or_larger_recognizer(candidate, sample)
            || !catalog::recommendable(sample)
        {
            continue;
        }
        if tight_recognition(sample) {
            if sample["usage_warning"] == "recognition" {
                return Some("비슷한 구성에서 음성 인식이 자주 늦었어요.");
            }
            return Some("내장 음성 검사에서 음성 인식이 느려 이 구성도 자막이 밀릴 수 있어요.");
        }
        if !delayed_input(sample)
            && (Device::limited_sample(sample) || sample["failed"] == true)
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

// A different translator receives the same transcript. A passed test of
// that exact pair still takes precedence over the neighboring observation.
fn recognition_miss(p: &Value, profiles: &[Value]) -> bool {
    p["slow"].is_null()
        && p["qwen"].is_string()
        && profiles.iter().any(|other| {
            other["id"] != p["id"]
                && other["qwen"] == p["qwen"]
                && other["content_warning"] == true
                && catalog::recommendable(other)
                && matches!(
                    other["content_issue"].as_str(),
                    Some("recognition" | "both")
                )
        })
}

pub(super) fn usable(p: &Value) -> bool {
    catalog::recommendable(p)
        && p["available"] == true
        && p["offline_only"] != true
        && p["test_blocked"] != true
        && p["suitability"] != "unsupported"
        && p["failed"] != true
        && p["needs_review"] != true
}

pub(super) fn reliable(p: &Value, profiles: &[Value]) -> bool {
    usable(p)
        && p["expired"] != true
        && p["content_warning"] != true
        && !Device::limited_sample(p)
        && !recognition_miss(p, profiles)
        && related_warning(p, profiles).is_none()
}

#[derive(Clone, Copy)]
enum Scope {
    System,
    Now { free: u64 },
}

pub(super) fn measured(p: &Value) -> bool {
    p["installed"] == true && Device::verified_sample(p, p["evidence"].as_str().unwrap_or_default())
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
    // Share the same retest threshold between the scan and the setup worker.
    // A retained warning can include timings without establishing a pass.
    pub(crate) fn verified_sample(sample: &Value, evidence: &str) -> bool {
        matches!(evidence, "sample" | "usage")
            && sample["expired"] != true
            && sample["slow"] == false
            && super::complete_sample(sample)
    }

    // Keep 20% of the paced sample budget for longer turns and other applications.
    pub(crate) fn limited_sample(sample: &Value) -> bool {
        sample["slow"] == true
            || sample["usage_warning"].is_string()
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
            let warning = related_warning(&profiles[i], profiles);
            let missed = recognition_miss(&profiles[i], profiles);
            profiles[i]["related_warning"] = if missed {
                "같은 음성 인식 모델로 검사했을 때 일부 표현을 확인하지 못했어요.".into()
            } else {
                warning.into()
            };
            if matches!(
                profiles[i]["suitability"].as_str(),
                Some("unsupported" | "possible_lag" | "content_warning")
            ) {
                continue;
            }
            if let Some(reason) = warning {
                profiles[i]["suitability"] = "possible_lag".into();
                profiles[i]["suitability_reason"] = reason.into();
            }
        }
    }

    // Stable advice uses installed hardware and verified results, never a single
    // load reading or a throughput probe that varies with competing work.
    pub(super) fn fits_system(&self, id: &str, p: &Value) -> bool {
        if self.cores == 0 || self.total == 0 || self.cpu.is_empty() {
            return false;
        }
        if measured(p) {
            if self.cpu_only
                && let Some(budget) = CpuBudget::for_profile(id)
            {
                return self.total >= budget.measured;
            }
            return self.total >= self.memory_floor(id, true).unwrap_or(u64::MAX);
        }
        if self.cpu_only {
            return matches!(id, "light" | "balanced")
                && CpuBudget::for_profile(id)
                    .is_some_and(|b| self.cores >= b.cores && b.fits_ram(self.total));
        }
        match id {
            "light" => self.budget >= 3 * GIB && self.total >= 3 * GIB,
            "balanced" => self.budget >= 5 * GIB && self.total >= 12 * GIB,
            "efficient" | "accurate" => self.large_recognizer(),
            "advanced" | "maximum" => self.supports_large(id),
            _ => false,
        }
    }

    pub(crate) fn system_recommendation(
        &self,
        profiles: &[Value],
        active: &str,
    ) -> (String, String) {
        self.rank(profiles, active, false, Scope::System)
    }

    // Used for optional tests only. This result never replaces the system
    // recommendation in the installer or diagnostic report.
    pub fn recommend(
        &self,
        profiles: &[Value],
        active: &str,
        slow: bool,
        free: u64,
    ) -> (String, String) {
        self.rank(profiles, active, slow, Scope::Now { free })
    }

    fn rank(&self, profiles: &[Value], active: &str, slow: bool, scope: Scope) -> (String, String) {
        let none = |reason: &str| (String::new(), reason.to_owned());
        if let Some((_, reason)) = self.metal_issue() {
            return none(reason);
        }
        if matches!(scope, Scope::Now { .. })
            && let Some(warning) = self.resource_warning()
        {
            return none(warning);
        }
        let current = profiles.iter().find(|p| p["id"] == active);
        // A manually chosen pair can stay visible without its measurements
        // changing the advice for the rest of the catalog.
        let recovery = current.is_none_or(catalog::recommendable)
            && (slow || current.is_some_and(|p| Self::limited_sample(p) || p["failed"] == true));
        let mut short_on_disk = false;
        let eligible: Vec<_> = profiles
            .iter()
            .filter(|p| {
                let Some(id) = p["id"].as_str() else {
                    return false;
                };
                if !catalog::is_profile(id)
                    || (recovery && id == active)
                    || (!catalog::PRESETS.contains(&id) && !measured(p))
                    || !reliable(p, profiles)
                {
                    return false;
                }
                let Scope::Now { free } = scope else {
                    return self.fits_system(id, p);
                };
                // A successful test never overrides current resource checks.
                let ready = |grade: &str| matches!(grade, "estimated_good" | "measured_good");
                if (id != active && p["load_warning"].is_string())
                    || !ready(p["suitability"].as_str().unwrap_or_default())
                    || !ready(self.suitability(id, p).0)
                {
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
        // Compare inactive direct pairs with one fixed reference. A faster
        // final result must not cost a full display tick on the first text.
        let preferred =
            |p: &Value| p["id"] == active || catalog::PRESETS.iter().any(|id| p["id"] == *id);
        let timing = |p: &Value| {
            (
                p["final_ms"].as_u64().unwrap_or(u64::MAX),
                p["first_ms"].as_u64().unwrap_or(u64::MAX),
            )
        };
        let tested = eligible.iter().copied().filter(|p| measured(p));
        let reference = tested.clone().filter(|p| preferred(p)).map(timing).min();
        let tick = crate::TICK.as_millis() as u64;
        let tested = tested.filter(|p| {
            preferred(p)
                || reference.is_none_or(|(end, first)| {
                    let (end_ms, first_ms) = timing(p);
                    end.saturating_sub(end_ms) >= tick && first_ms.saturating_sub(first) < tick
                })
        });
        // A short check cannot establish sustained throughput. Prefer the active
        // pair when repeated meetings and a verified sample agree that it fits.
        if let Some(p) = tested
            .clone()
            .filter(|p| {
                p["evidence"] == "usage"
                    && (matches!(scope, Scope::System) || p["load_warning"].is_null())
            })
            .max_by_key(|p| {
                let tier = catalog::PRESETS.iter().position(|id| p["id"] == *id);
                (p["id"] == active, tier, std::cmp::Reverse(timing(p)))
            })
        {
            return (
                p["id"].as_str().unwrap_or_default().into(),
                "최근 번역에서 지연이 반복되지 않았어요.".into(),
            );
        }
        // With only unselected custom pairs left, final delays within a
        // display tick are a tie. Favor the earlier first translation.
        let proven = tested.clone().min_by_key(|p| timing(p));
        let proven = if let Some(best) = proven.filter(|_| reference.is_none()) {
            let limit = timing(best).0.saturating_add(tick);
            tested.filter(|p| timing(p).0 < limit).min_by_key(|p| {
                let (end, first) = timing(p);
                (first, end)
            })
        } else {
            proven
        };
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
                    p["usage_warning"].is_string()
                        || (p["final_ms"].is_u64()
                            && p["asr_ratio"].is_number()
                            && Self::limited_sample(p))
                }) else {
                    return true;
                };
                if delayed_input(source) {
                    return false;
                }
                if tight_recognition(source) {
                    return source["hy"] == candidate["hy"]
                        && source["qwen"] != candidate["qwen"]
                        && source["recognizer_kind"] != "whisper";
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
            // A short speed test is not an accuracy comparison. Keep a
            // non-selected custom pair as a fallback behind safe presets.
            let selected = find(active).filter(|p| measured(p));
            if selected.is_none()
                && let Some((id, p)) = presets.next()
            {
                if matches!(scope, Scope::System) {
                    return (
                        id.into(),
                        p["description"].as_str().unwrap_or_default().into(),
                    );
                }
                return (
                    id.into(),
                    format!("예상 추천 · {}", predicted_reason(id, self.cpu_only)),
                );
            }
            if let Some(mut p) = selected.or(proven) {
                // A reviewed CPU recognizer can move up only after the exact
                // pair keeps both delays within one display tick on this PC.
                if self.cpu_only {
                    let (end, first) = timing(p);
                    if let Some(upgrade) =
                        trials::whisper_upgrades(p).iter().rev().find_map(|asr| {
                            eligible.iter().copied().find(|other| {
                                let (other_end, other_first) = timing(other);
                                other["qwen"] == *asr
                                    && other["hy"] == p["hy"]
                                    && measured(other)
                                    && other_end.saturating_sub(end) < tick
                                    && other_first.saturating_sub(first) < tick
                            })
                        })
                    {
                        p = upgrade;
                    }
                }
                return (
                    p["id"].as_str().unwrap_or_default().into(),
                    measured_reason(p),
                );
            }
        }
        if matches!(scope, Scope::System) {
            let mut candidates = profiles
                .iter()
                .filter(|p| catalog::recommendable(p))
                .peekable();
            if self.cpu_only
                && candidates.peek().is_some()
                && candidates.all(|p| p["test_blocked"] == true)
            {
                none("이 컴퓨터의 전체 메모리로는 가장 작은 구성도 검사할 수 없습니다.")
            } else if recovery {
                none("다른 앱을 닫은 뒤 성능을 다시 측정하세요.")
            } else if self.cpu_only && self.total > 0 && !CpuBudget::LIGHT.fits_ram(self.total) {
                none("메모리를 적게 쓰는 구성으로 속도를 확인합니다.")
            } else {
                none("다시 분석하거나 전체 모델에서 다른 구성을 찾아보세요.")
            }
        } else if short_on_disk {
            none("실행 가능한 구성을 설치할 디스크 여유 공간이 부족합니다.")
        } else if recovery {
            none("다른 앱을 닫은 뒤 성능을 다시 측정하세요.")
        } else if self.cpu_only && !self.cpu_observed() {
            none("기기 성능 정보가 부족합니다. 기기를 다시 분석하세요.")
        } else if self.cpu_only && self.cores < CpuBudget::LIGHT.cores {
            none("사용 가능한 CPU 코어가 4개 미만이라 자동 추천을 보류합니다.")
        } else if self.cpu_only && self.available < CpuBudget::LIGHT.estimated {
            none("기본 구성에 필요한 메모리가 부족합니다. 다른 앱을 닫고 다시 분석하세요.")
        } else if !self.cpu_only && (1..3 * super::GIB).contains(&self.available) {
            none("사용 가능한 메모리가 부족합니다. 다른 앱을 닫고 기기를 다시 분석하세요.")
        } else {
            none("기기 성능과 메모리 여유를 확인한 뒤 다시 분석하세요.")
        }
    }
}
