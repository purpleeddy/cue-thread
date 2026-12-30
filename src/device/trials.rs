//! One optional comparison, never an inferred speed grade or an installation.
use super::{CpuBudget, Device, recommendation};
use crate::catalog;
use serde_json::Value;

const SMALL: &str = "wsmall_hy18q4";
const SMALL_Q8: &str = "wsmall_hy18q8";
const TURBO: &str = "turbo_hy18q4";
const LITE: &str = "qwen17lite_hy18q4";
const IQ2: &str = "qwen17_hy7iq2";

// Order for comparing reviewed recognizers with the same translator. Each
// pair must qualify on this platform independently of the two endpoints.
const WHISPER: [&str; 5] = ["wsmall", "wsmallq8", "wmediumq5", "turboq5", "turbo"];

fn whisper_step(p: &Value) -> Option<usize> {
    if p["recognizer_kind"] != "whisper" || !matches!(p["hy"].as_str(), Some("hy18q4" | "hy18q8")) {
        return None;
    }
    WHISPER.iter().position(|asr| p["qwen"] == *asr)
}

// Only introduce a new comparison when at least one side is a middle
// variant. Small and Turbo keep their existing timing-based tie rules.
pub(super) fn whisper_upgrades(p: &Value) -> &'static [&'static str] {
    match whisper_step(p) {
        Some(0) => &WHISPER[1..WHISPER.len() - 1],
        Some(i) => &WHISPER[i + 1..],
        None => &[],
    }
}

fn whisper_pair(asr: &str, mt: &str) -> Option<&'static str> {
    catalog::catalog().ok()?["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["qwen"] == asr && p["hy"] == mt)?["id"]
        .as_str()
}

fn reference_id<'a>(profiles: &[Value], id: &'a str) -> &'a str {
    if !id.is_empty()
        && profiles
            .iter()
            .any(|p| p["id"] == id && !catalog::recommendable(p))
    {
        ""
    } else {
        id
    }
}

#[derive(Default)]
pub(crate) struct Comparison {
    pub trial: &'static str,
    pub trial_reason: &'static str,
    pub alternative: String,
}

impl Device {
    // Keep a ready, lighter setup separate from a test. Marking a tested
    // pair as a trial would force it through the installer again.
    pub(crate) fn comparison(
        &self,
        profiles: &[Value],
        active: &str,
        recommended: &str,
        free: u64,
    ) -> Comparison {
        let active = reference_id(profiles, active);
        let recommended = reference_id(profiles, recommended);
        let (ready, _) = self.recommend(profiles, active, false, free);
        let mut reference = recommended;
        // On a compact PC, Light can fit the current free RAM while still
        // requiring a first test. Keep Small's targeted content check available.
        let estimate_only = self.cpu_only
            && recommended.is_empty()
            && !ready.is_empty()
            && (active.is_empty()
                || profiles
                    .iter()
                    .any(|p| p["id"] == active && whisper_step(p).is_some()))
            && profiles.iter().any(|p| {
                p["id"] == ready && p["test_first"] == true && p["suitability"] == "estimated_good"
            });
        if ready != recommended && !estimate_only {
            let memory_short = self.cpu_only
                && self.available_memory().is_some_and(|bytes| {
                    profiles.iter().any(|p| {
                        p["id"] == recommended
                            && p["memory_bytes"].as_u64().is_some_and(|n| bytes < n)
                    })
                });
            if !memory_short || self.current_warning().is_some() {
                return Comparison::default();
            }
            if !ready.is_empty() {
                return Comparison {
                    alternative: ready,
                    ..Default::default()
                };
            }
            reference = "";
        }
        let (trial, trial_reason) = self
            .trial_candidate(profiles, active, reference, free)
            .unwrap_or_default();
        Comparison {
            trial,
            trial_reason,
            ..Default::default()
        }
    }

    // Stable first test for a compact PC. Browsing order alone is not
    // evidence that a model is safe to suggest.
    pub(crate) fn memory_saver(&self, profiles: &[Value], defaults: &[&str]) -> &'static str {
        if self.cpu_only
            && defaults.contains(&SMALL)
            && profiles.iter().any(|p| {
                p["id"] == SMALL
                    && p["test_first"] == true
                    && p["slow"].is_null()
                    && recommendation::reliable(p, profiles)
            })
        {
            SMALL
        } else {
            ""
        }
    }

    pub(crate) fn trial_candidate(
        &self,
        profiles: &[Value],
        active: &str,
        recommended: &str,
        free: u64,
    ) -> Option<(&'static str, &'static str)> {
        if self.cpu.is_empty()
            || !self.cpu_observed()
            || self.resource_warning().is_some()
            || self.metal_issue().is_some()
            || self.cores < CpuBudget::LIGHT.cores
            || (!self.cpu_only
                && (self.budget == 0
                    || self.cpu_ns == 0
                    || !self.bandwidth.is_finite()
                    || self.bandwidth <= 0.))
        {
            return None;
        }
        let active = reference_id(profiles, active);
        let recommended = reference_id(profiles, recommended);
        let lookup = |id: &str| {
            profiles
                .iter()
                .find(|p| p["id"] == id && catalog::recommendable(p))
        };
        let eligible = |id: &str| {
            let Some(p) = lookup(id) else { return false };
            if id == active
                || p["test_deferred"] == true
                || id == recommended
                || !catalog::is_profile(id)
                || !p["slow"].is_null()
                || p["suitability"] != "unknown"
                || !recommendation::enough_disk(p, free)
                || !recommendation::reliable(p, profiles)
            {
                return false;
            }
            if let Some(budget) = CpuBudget::for_profile(id) {
                return self.cpu_only
                    && self.cores >= budget.cores
                    && self.total >= budget.minimum
                    && self.available >= budget.estimated;
            }
            // A direct trial needs the same initial working space as setup.
            p["runtime_bytes"].is_u64() && self.has_headroom(id, false)
        };
        let current = lookup(active);
        if !active.is_empty()
            && current.is_none_or(|p| p["failed"] == true || p["suitability"] == "unsupported")
        {
            return None;
        }
        let pick = |ids: &[&'static str], reason: &'static str| {
            ids.iter()
                .copied()
                .find(|id| eligible(id))
                .map(|id| (id, reason))
        };
        let compare_asr = |p: &Value, reason: &'static str| {
            let mt = p["hy"].as_str()?;
            whisper_upgrades(p)
                .iter()
                .filter_map(|asr| whisper_pair(asr, mt))
                .find(|id| eligible(id))
                .map(|id| (id, reason))
        };
        // A proven recovery is preferable to asking for another download.
        if let Some(p) = current.filter(|p| Self::limited_sample(p)) {
            if lookup(recommended).is_some_and(|r| r["suitability"] == "measured_good") {
                return None;
            }
            // Speed alone cannot tell which component to keep after a content miss.
            if p["content_warning"] == true
                || p["needs_review"] == true
                || recommendation::delayed_input(p)
            {
                return None;
            }
            if recommendation::tight_recognition(p) {
                let (small, turbo) = match p["hy"].as_str()? {
                    "hy18q4" => (SMALL, TURBO),
                    "hy18q8" => (SMALL_Q8, "turbo_hy18q8"),
                    _ => return None,
                };
                // Even a new Whisper variant must step back to a known compact
                // checkpoint. A smaller download is not a speed measurement.
                if p["recognizer_kind"] == "whisper"
                    || (self.cpu_only && self.available < CpuBudget::LIGHT.estimated)
                {
                    return pick(&[small], "recognition");
                }
                return pick(&[turbo, small], "recognition");
            }
            // Keep recognition fixed when only translation is late.
            return match (p["qwen"].as_str()?, p["hy"].as_str()?) {
                ("qwen17" | "qwen17cpu", "hy7q4" | "hy7q8") => pick(&[IQ2], "translation"),
                ("qwen17cpu", "hy18q8") => pick(&["efficient"], "translation"),
                (asr, "hy18q8") if whisper_step(p).is_some() => {
                    pick(&[whisper_pair(asr, "hy18q4")?], "translation")
                }
                ("qwen17lite", "hy18q8") if !self.cpu_only => pick(&[LITE], "translation"),
                _ => None,
            };
        }
        if recommended.is_empty() {
            // Change one stage only when the built-in references identify
            // it. A speed warning or an older, unattributed miss is ambiguous.
            let checked = if active.is_empty() || catalog::PRESETS.contains(&active) {
                lookup(SMALL)
            } else {
                current.filter(|p| whisper_step(p).is_some())
            };
            if self.cpu_only
                && let Some(p) = checked.filter(|p| p["content_warning"] == true)
            {
                if p["installed"] != true
                    || p["expired"] == true
                    || !super::complete_sample(p)
                    || Self::limited_sample(p)
                    || !recommendation::usable(p)
                {
                    return None;
                }
                return match p["content_issue"].as_str() {
                    Some("recognition") => compare_asr(p, "check_recognition").or_else(|| {
                        let id = whisper_pair("turbo", p["hy"].as_str()?)?;
                        pick(&[id], "check_recognition")
                    }),
                    Some("translation") if p["hy"] == "hy18q4" => {
                        let id = whisper_pair(p["qwen"].as_str()?, "hy18q8")?;
                        pick(&[id], "check_translation")
                    }
                    _ => None,
                };
            }
            // Do not turn missing telemetry, disk errors or an engine failure
            // into a low-memory diagnosis.
            if self.cpu_only
                && self.available < CpuBudget::LIGHT.estimated
                && (active.is_empty() || catalog::PRESETS.contains(&active))
                && lookup("light").is_some_and(|p| p["available"] == true && p["failed"] != true)
            {
                return pick(&[SMALL], "memory");
            }
            return None;
        }
        if current.is_some_and(|p| p["suitability"] != "measured_good") {
            return None;
        }
        if self.cpu_only
            && (active.is_empty() || active == recommended)
            && let Some(p) = lookup(recommended)
            && whisper_step(p).is_some()
            && p["suitability"] == "measured_good"
            && recommendation::measured(p)
            && recommendation::reliable(p, profiles)
        {
            return compare_asr(p, "upgrade");
        }
        // Optional comparisons on healthy machines. Increase only one axis
        // at a time. Larger CPU presets remain test-only until a local pass.
        match recommended {
            "light" if self.cpu_only => pick(&["efficient"], "upgrade"),
            "balanced" if self.cpu_only && active.is_empty() => {
                pick(&["accurate", "efficient"], "upgrade")
            }
            "balanced" if self.cpu_only => pick(&["accurate"], "upgrade"),
            "accurate" if self.cpu_only && self.supports_large("advanced") => {
                pick(&["advanced"], "upgrade")
            }
            "advanced" if self.cpu_only && self.supports_large("maximum") => {
                pick(&["maximum"], "upgrade")
            }
            "efficient" if !self.cpu_only => pick(&[LITE], "memory"),
            "accurate" if !self.cpu_only && self.load < 0.5 && self.fast_asr("accurate") => {
                pick(&[IQ2], "upgrade")
            }
            _ => None,
        }
    }

    // Reserve the same OS headroom as the initial CPU estimate. A temporary
    // change in free memory can defer a test but never add or remove a card.
    pub(crate) fn comparison_defaults(&self, profiles: &[Value]) -> Vec<&'static str> {
        let mut presets = self.tiers();
        if !self.cpu_only || self.total == 0 {
            return presets;
        }
        let usable = |id: &str| {
            profiles
                .iter()
                .find(|p| p["id"] == id)
                .is_some_and(recommendation::usable)
        };
        presets.retain(|id| {
            CpuBudget::for_profile(id).is_some_and(|b| b.fits_ram(self.total)) && usable(id)
        });
        // Extra RAM alone does not make a four-core processor faster.
        let below_balanced = CpuBudget::for_profile("balanced")
            .is_some_and(|budget| (1..budget.cores).contains(&self.cores));
        let slots = 3usize
            .saturating_sub(presets.len())
            .max(usize::from(below_balanced));
        // Vary the recognizer before showing a second translation precision.
        let middle = WHISPER[1..WHISPER.len() - 1].iter().filter_map(|asr| {
            let id = whisper_pair(asr, "hy18q4")?;
            let p = profiles.iter().find(|p| p["id"] == id)?;
            recommendation::reliable(p, profiles).then_some(id)
        });
        let mut compact: Vec<_> = std::iter::once(SMALL)
            .chain(middle.take(1))
            .chain([TURBO, SMALL_Q8, "turbo_hy18q8"])
            .filter(|id| usable(id))
            .take(slots)
            .collect();
        compact.sort_by_key(|id| id.starts_with("turbo"));
        compact.extend(presets);
        compact.truncate(4);
        compact
    }
}
