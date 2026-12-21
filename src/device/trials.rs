//! One optional comparison, never an inferred speed grade or an installation.
use super::{CpuBudget, Device, GIB};
use crate::catalog;
use serde_json::Value;

const SMALL: &str = "wsmall_hy18q4";
const TURBO: &str = "turbo_hy18q4";
const LITE: &str = "qwen17lite_hy18q4";
const IQ2: &str = "qwen17_hy7iq2";

impl Device {
    pub(crate) fn trial_candidate(
        &self,
        profiles: &[Value],
        active: &str,
        recommended: &str,
        free: u64,
    ) -> Option<(&'static str, &'static str)> {
        if !self.cpu_observed()
            || self.resource_warning().is_some()
            || self.metal_issue().is_some()
            || self.cores < 4
            || (!self.cpu_only
                && (self.budget == 0
                    || self.cpu_ns == 0
                    || !self.bandwidth.is_finite()
                    || self.bandwidth <= 0.))
        {
            return None;
        }
        let lookup = |id: &str| profiles.iter().find(|p| p["id"] == id);
        let eligible = |id: &str| {
            let Some(p) = lookup(id) else { return false };
            if id == active
                || id == recommended
                || !catalog::is_profile(id)
                || p["available"] != true
                || p["failed"] == true
                || !p["slow"].is_null()
                || p["suitability"] != "unknown"
                || !super::recommendation::enough_disk(p, free)
                || super::recommendation::related_warning(p, profiles).is_some()
            {
                return false;
            }
            if let Some(budget) = CpuBudget::for_profile(id) {
                return self.cpu_only
                    && self.cores >= budget.cores
                    && self.total >= budget.minimum
                    && self.available >= budget.estimated;
            }
            // Use the sizes of this platform's resolved components. In particular
            // CPU Qwen and Metal Qwen share profile IDs, not runtime footprints.
            let reserve =
                if self.cpu_only && matches!(p["qwen"].as_str(), Some("qwen17cpu" | "qwen06cpu")) {
                    GIB
                } else {
                    0
                };
            p["asr_bytes"]
                .as_u64()
                .and_then(|a| a.checked_add(p["mt_bytes"].as_u64()?))
                .and_then(|n| n.checked_add(reserve))
                .is_some_and(|n| self.direct_headroom(n))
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
        // A proven recovery is preferable to asking for another download.
        if let Some(p) = current.filter(|p| Self::limited_sample(p)) {
            if lookup(recommended).is_some_and(|r| r["suitability"] == "measured_good") {
                return None;
            }
            if super::recommendation::tight_recognition(p) {
                let (small, turbo) = match p["hy"].as_str()? {
                    "hy18q4" => (SMALL, TURBO),
                    "hy18q8" => ("wsmall_hy18q8", "turbo_hy18q8"),
                    _ => return None,
                };
                return match p["qwen"].as_str()? {
                    "wsmall" => None,
                    "turbo" => pick(&[small], "recognition"),
                    _ if self.cpu_only && self.available < 7 * GIB => pick(&[small], "recognition"),
                    _ => pick(&[turbo, small], "recognition"),
                };
            }
            // Keep recognition fixed when only translation is late.
            return match (p["qwen"].as_str()?, p["hy"].as_str()?) {
                ("qwen17" | "qwen17cpu", "hy7q4" | "hy7q8") => pick(&[IQ2], "translation"),
                ("qwen17cpu", "hy18q8") => pick(&["efficient"], "translation"),
                ("wsmall", "hy18q8") => pick(&[SMALL], "translation"),
                ("turbo", "hy18q8") => pick(&[TURBO], "translation"),
                ("qwen17lite", "hy18q8") if !self.cpu_only => pick(&[LITE], "translation"),
                _ => None,
            };
        }
        if recommended.is_empty() {
            // Do not turn missing telemetry, disk errors or an engine failure
            // into a low-memory diagnosis.
            if self.cpu_only
                && self.available < 7 * GIB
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

    // Preserve the current quick pick and recommendation even when both are
    // custom. A test occupies one of the four existing comparison slots.
    pub(crate) fn include_trial(
        mut tiers: Vec<&'static str>,
        recommended: &str,
        current: &str,
        trial: &str,
    ) -> Vec<&'static str> {
        if !trial.is_empty()
            && let Some(id) = catalog::ids().find(|&id| id == trial)
            && !tiers.contains(&id)
        {
            if tiers.len() >= 4
                && let Some(pos) = tiers
                    .iter()
                    .rposition(|&t| t != "light" && t != recommended && t != current)
            {
                tiers.remove(pos);
            }
            tiers.push(id);
            tiers.sort_by_key(|t| catalog::ids().position(|id| id == *t));
        }
        tiers
    }
}
