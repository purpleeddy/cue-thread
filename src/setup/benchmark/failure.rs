//! Only closed categories cross the benchmark boundary. Worker failures can
//! contain native errors, paths or model output, none of which belong in a report.
use crate::{device::Device, models};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::setup) enum Stage {
    Verification,
    Resources,
    RuntimeStartup,
    RecognitionLoad,
    RecognitionInference,
    TranslationLoad,
    TranslationInference,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Code {
    FilesMissing,
    FilesChanged,
    Integrity,
    FileAccess,
    InsufficientMemory,
    InsufficientHeadroom,
    RecognitionUnavailable,
    TranslationUnavailable,
    Timeout,
    NoTranscript,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::setup) struct Failure {
    failure_stage: Stage,
    failure_code: Code,
}

impl Stage {
    const fn with(self, code: Code) -> Failure {
        Failure {
            failure_stage: self,
            failure_code: code,
        }
    }

    pub fn failed(self, message: &str) -> Failure {
        self.timeout(message).unwrap_or(self.with(Code::Unknown))
    }

    pub(super) fn timeout(self, message: &str) -> Option<Failure> {
        // Match only explicit deadlines, never guess from a slow response or
        // from the text of a native error.
        use models::{
            ASR_TIMEOUT_MESSAGE, MT_LOAD_TIMEOUT_MESSAGE, MT_TIMEOUT_MESSAGE, PROBE_TIMEOUT_MESSAGE,
        };
        let stage = match (self, message) {
            (Self::RuntimeStartup, PROBE_TIMEOUT_MESSAGE)
            | (Self::RecognitionLoad | Self::RecognitionInference, ASR_TIMEOUT_MESSAGE)
            | (Self::TranslationInference, MT_TIMEOUT_MESSAGE) => self,
            (Self::TranslationLoad | Self::TranslationInference, MT_LOAD_TIMEOUT_MESSAGE) => {
                Self::TranslationLoad
            }
            _ => return None,
        };
        Some(stage.with(Code::Timeout))
    }
}

impl Failure {
    pub const NO_TRANSCRIPT: Self = Stage::RecognitionInference.with(Code::NoTranscript);
    pub const BLOCKED: Self = Stage::Resources.with(Code::InsufficientMemory);
    pub const VERIFY_TIMEOUT: Self = Stage::Verification.with(Code::Timeout);

    pub fn startup(message: &str) -> Self {
        Self::verification(message).unwrap_or_else(|| Stage::RuntimeStartup.failed(message))
    }

    pub fn verification(message: &str) -> Option<Self> {
        // The store worker exposes a fixed set of translated messages. Do not
        // treat a download, selection conflict or cancellation as a bad file.
        Some(Stage::Verification.with(match message {
            "모델 파일을 찾을 수 없습니다. 모델을 다시 설치하세요." => {
                Code::FilesMissing
            }
            "모델 파일이 변경되었습니다. 다시 확인하세요." => Code::FilesChanged,
            "모델 파일 크기가 다릅니다. 다시 설치하세요."
            | "모델 무결성 검사에 실패했습니다. 다시 설치하세요." => {
                Code::Integrity
            }
            "모델 폴더에 접근할 수 없습니다. 폴더의 읽기 및 쓰기 권한을 확인하세요."
            | "모델 파일을 읽거나 저장하지 못했습니다. 저장 장치와 폴더 권한을 확인하세요." => {
                Code::FileAccess
            }
            models::FILES_UNAVAILABLE => Code::Unknown,
            _ => return None,
        }))
    }

    pub fn deferred(device: &Device, required: Option<u64>) -> Self {
        let low_memory = device
            .available_memory()
            .zip(required)
            .is_some_and(|(free, need)| free < need);
        Stage::Resources.with(if low_memory || device.resource_warning().is_some() {
            Code::InsufficientHeadroom
        } else {
            Code::Unknown
        })
    }

    // Only a missed runtime deadline warrants another system probe. Keep file
    // errors and unsuccessful recognition visible, even on a busy machine.
    pub fn defer_timeout(self, measure: fn() -> Device) -> Option<Self> {
        if self.failure_code != Code::Timeout || self.failure_stage == Stage::Verification {
            return None;
        }
        measure()
            .resource_warning()
            .map(|_| Stage::Resources.with(Code::InsufficientHeadroom))
    }

    pub fn runtime(ready: &Result<(bool, bool), String>) -> Option<Self> {
        // The probe returns translation first, then recognition.
        Some(match ready {
            Ok((true, true)) => return None,
            Ok((true, false)) => Stage::RuntimeStartup.with(Code::RecognitionUnavailable),
            Ok((false, true)) => Stage::RuntimeStartup.with(Code::TranslationUnavailable),
            Ok((false, false)) => Stage::RuntimeStartup.with(Code::Unknown),
            Err(message) => Self::startup(message),
        })
    }

    pub fn message(self) -> &'static str {
        use Code::*;
        match (self.failure_stage, self.failure_code) {
            (Stage::RuntimeStartup, RecognitionUnavailable) => {
                "음성 인식 엔진을 확인하지 못했습니다. ‘다시 분석’을 누르세요."
            }
            (Stage::RuntimeStartup, TranslationUnavailable) => {
                "로컬 번역 엔진을 확인하지 못했습니다. ‘다시 분석’을 누르세요."
            }
            (Stage::RuntimeStartup, _) => {
                "모델 실행 환경을 확인하지 못했습니다. ‘다시 분석’을 누르세요."
            }
            (Stage::RecognitionLoad | Stage::RecognitionInference, Timeout) => {
                "음성 인식 검사 시간이 초과되었습니다. 더 작은 음성 인식 모델을 비교하세요."
            }
            (Stage::TranslationLoad | Stage::TranslationInference, Timeout) => {
                "번역 검사 시간이 초과되었습니다. 더 작은 번역 모델을 비교하세요."
            }
            (Stage::RecognitionLoad, _) => {
                "음성 인식 모델을 불러오지 못했습니다. 다른 앱을 닫고 다시 검사하세요."
            }
            (Stage::RecognitionInference, NoTranscript) => {
                "최종 음성 인식 결과가 없습니다. 모델을 재검사하세요."
            }
            (Stage::RecognitionInference, _) => {
                "내장 음성을 인식하지 못했습니다. 모델을 재검사하세요."
            }
            (Stage::TranslationLoad, _) => {
                "번역 모델을 불러오지 못했습니다. 다른 앱을 닫고 다시 검사하세요."
            }
            (Stage::TranslationInference, _) => {
                "샘플을 번역하지 못했습니다. 번역 모델을 다시 검사하세요."
            }
            (Stage::Verification, _) => models::FILES_UNAVAILABLE,
            (Stage::Resources, InsufficientMemory) => {
                "이 컴퓨터의 전체 메모리가 검사 기준보다 적습니다. 더 작은 구성을 선택하세요."
            }
            (Stage::Resources, _) => {
                "파일 확인을 마쳤습니다. 다른 작업을 마친 뒤 성능을 측정하세요."
            }
            (Stage::Unknown, _) => {
                "최근 실행 검사에 실패했습니다. 설치를 확인한 뒤 성능을 다시 측정하세요."
            }
        }
    }

    pub fn annotate(self, value: &mut Value) {
        value["failure_stage"] = json!(self.failure_stage);
        value["failure_code"] = json!(self.failure_code);
    }
}

impl From<Failure> for String {
    fn from(failure: Failure) -> String {
        failure.message().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_errors_disclose_only_the_call_site_and_explicit_deadlines() {
        let native = "timeout? /private/folder private speech Authorization: secret";
        for (stage, name, deadline) in [
            (
                Stage::RuntimeStartup,
                "runtime_startup",
                models::PROBE_TIMEOUT_MESSAGE,
            ),
            (
                Stage::RecognitionLoad,
                "recognition_load",
                models::ASR_TIMEOUT_MESSAGE,
            ),
            (
                Stage::RecognitionInference,
                "recognition_inference",
                models::ASR_TIMEOUT_MESSAGE,
            ),
            (
                Stage::TranslationLoad,
                "translation_load",
                models::MT_LOAD_TIMEOUT_MESSAGE,
            ),
            (
                Stage::TranslationInference,
                "translation_inference",
                models::MT_TIMEOUT_MESSAGE,
            ),
        ] {
            let error = stage.failed(native);
            assert_eq!(
                json!(error),
                json!({"failure_stage":name,"failure_code":"unknown"})
            );
            assert!(!error.message().contains("private"));
            assert_eq!(
                json!(stage.failed(deadline)),
                json!({"failure_stage":name,"failure_code":"timeout"})
            );
        }
        assert!(Failure::verification(native).is_none());
        assert!(Failure::verification("작업 중단").is_none());
        assert_eq!(
            Failure::verification("모델 무결성 검사에 실패했습니다. 다시 설치하세요.").unwrap(),
            Stage::Verification.with(Code::Integrity),
        );
    }

    #[test]
    fn only_an_engine_timeout_with_new_resource_pressure_defers_a_test() {
        let healthy = || Device::from_cpu_probe(br#"{"load":0.11}"#);
        let busy = || Device::from_cpu_probe(br#"{"load":0.81}"#);
        let pressure = || Device::from_cpu_probe(br#"{"pressure":2}"#);
        let deferred = Stage::Resources.with(Code::InsufficientHeadroom);
        for failure in [
            Stage::RecognitionInference.failed(models::ASR_TIMEOUT_MESSAGE),
            Stage::TranslationInference.failed(models::MT_TIMEOUT_MESSAGE),
            Stage::TranslationLoad.failed(models::MT_LOAD_TIMEOUT_MESSAGE),
            Stage::RuntimeStartup.failed(models::PROBE_TIMEOUT_MESSAGE),
        ] {
            assert_eq!(failure.defer_timeout(healthy), None);
            assert_eq!(failure.defer_timeout(busy), Some(deferred));
            assert_eq!(failure.defer_timeout(pressure), Some(deferred));
        }
        for failure in [
            Failure::NO_TRANSCRIPT,
            Failure::VERIFY_TIMEOUT,
            Stage::RecognitionLoad.failed("timeout"),
            Stage::Verification.with(Code::Integrity),
        ] {
            assert!(
                failure
                    .defer_timeout(|| panic!("unexpected probe"))
                    .is_none()
            );
        }
    }

    #[test]
    fn absent_resource_readings_do_not_diagnose_a_memory_shortage() {
        let limited = Device::from_cpu_probe(br#"{"total":8589934592,"available":1073741824}"#);
        let unknown = Device::from_cpu_probe(b"{}");
        assert_eq!(
            Failure::deferred(&limited, Some(4 << 30)).failure_code,
            Code::InsufficientHeadroom
        );
        assert_eq!(
            Failure::deferred(&unknown, Some(4 << 30)).failure_code,
            Code::Unknown
        );
        assert_eq!(Failure::BLOCKED.failure_code, Code::InsufficientMemory);
    }
}
