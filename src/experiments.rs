//! Snapshot process-wide experiment options once, before any worker starts.
//! Replay records the same option values used by the pipeline.
use std::{env, path::PathBuf, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TranslationMode {
    Default,
    SelectiveContext,
    SemanticFidelity,
    SourceOnly,
    ContextBaseline,
    RecentTwo,
}

impl From<&str> for TranslationMode {
    fn from(value: &str) -> Self {
        match value {
            "selective_context" => Self::SelectiveContext,
            "semantic_fidelity" => Self::SemanticFidelity,
            "source_only" => Self::SourceOnly,
            "context_baseline" => Self::ContextBaseline,
            "recent_two" => Self::RecentTwo,
            _ => Self::Default,
        }
    }
}

pub(crate) struct Experiments {
    pub speaker: Option<String>,
    pub previews: Option<String>,
    pub audio_wake: Option<String>,
    pub translation: Option<String>,
    pub asr_cadence: Option<String>,
    pub asr_context: String,
    pub gate: String,
    pub speech_vad: Option<PathBuf>,
    pub timeline: Option<(PathBuf, PathBuf)>,
}

pub(crate) static OPTIONS: LazyLock<Experiments> = LazyLock::new(|| {
    let option = |name: &str| env::var(format!("CUETHREAD_EXPERIMENT_{name}")).ok();
    let model = |name: &str| {
        env::var_os(format!("CUETHREAD_EXPERIMENT_{name}"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    Experiments {
        speaker: option("SPEAKER"),
        previews: option("PREVIEWS"),
        audio_wake: option("AUDIO_WAKE"),
        translation: option("TRANSLATION"),
        asr_cadence: option("ASR_CADENCE"),
        asr_context: option("ASR_CONTEXT").unwrap_or_default(),
        gate: option("GATE").unwrap_or_default(),
        speech_vad: model("SPEECH_VAD_MODEL"),
        timeline: model("SEGMENTATION").zip(model("TIMELINE_EMBEDDING")),
    }
});
