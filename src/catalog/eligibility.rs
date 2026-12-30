//! Shared by the catalog resolver and the fresh-install package check.
use serde_json::Value;

// Add an exact (build target, profile ID) only after a separate recommendation
// review for that pair. Signed catalog entries never populate this list.
pub(super) const REVIEWED: &[(&str, &str)] = &[];

pub(super) fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

pub(super) fn apply(data: &mut Value, target: &str, reviewed: &[(&str, &str)]) -> Option<()> {
    for pair in data["profiles"].as_array_mut()? {
        // The shared catalog cannot grant eligibility to all platforms.
        if pair["access"] == "eligible" {
            return None;
        }
        if pair["access"] == "experimental" && reviewed.contains(&(target, pair["id"].as_str()?)) {
            pair["access"] = "eligible".into();
        }
    }
    Some(())
}
