# 로컬 화자 특징 추출

[화자 구분 엔진](../src/speaker_engine.rs)은 세션마다 CueThread 실행 파일을 `--speaker-worker`로 시작합니다. 이 Rust 작업 프로세스는 [sherpa-onnx C API](../src/speaker_engine/native.rs)를 호출해 WeSpeaker VoxCeleb ResNet34 모델로 256차원 특징 벡터를 추출합니다. 앱에서 L2 정규화와 화자 일치 판정을 담당합니다. 음성은 16 kHz 모노 부호 있는 16비트 리틀 엔디언 PCM으로 파이프를 통해 전달합니다. 작업 프로세스는 전사를 받지 않고 음성을 저장하거나 외부로 보내지 않습니다.

## 설치

처음 설치할 때 **화자 구분 함께 설치**를 선택하거나, 나중에 **추천 구성**이나 **전체 모델**에서 **화자 구분 → 추가 설치**를 누르세요. **설정 → 번역 → 화자 구분**에서 켜고 끌 수 있습니다. 파일을 삭제하려면 **설치한 모델 → 모델 삭제…**에서 화자 구분 모델을 고르세요. [화자 구분 모델 사용법](../docs/guide.md#화자-구분-모델)

앱은 설치한 모델로 내장 음성의 특징을 추출해 본 뒤 준비 상태를 표시합니다. 선택한 음성 인식과 번역 모델은 그대로 유지합니다. 현재 [모델 저장 위치](models.README.md#모델-저장과-복구)의 `components/speaker`를 우선 사용합니다. 기본 위치에서는 이전 버전의 `SpeakerModels/active.json`과 설치 파일도 확인합니다. `CUETHREAD_SPEAKER_HOME`은 이전 설치본을 찾을 때만 사용합니다.

마이크 음성 감지용 `--microphone-gate`는 앱에 포함된 Silero VAD를 사용합니다. 화자 구분 가중치를 설치하지 않아도 동작합니다.

## 배포 파일과 출처

sherpa-onnx [공식 화자 모델 배포판](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models)의 `wespeaker_en_voxceleb_resnet34.onnx` 파일은 26,534,404바이트입니다. 아래 값으로 SHA-256을 확인합니다.

```text
6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8
```

이 해시는 2026년 12월 7일에 전체 평균을 이용한 특징 정규화가 수정된 버전에 해당합니다. 이전 버전에서 서로 다른 화자 사이의 유사도가 높았던 문제는 [원본 프로젝트의 수정 기록](https://github.com/k2-fsa/sherpa-onnx/issues/4405)에서 확인할 수 있습니다. 작업 프로세스는 모델을 로드할 때마다 전체 파일의 SHA-256을 확인합니다. 이전 모델로 대체하거나 해시가 다른 모델 사이에서 화자 중심 벡터를 재사용하지 마세요.

macOS, Windows, Ubuntu 모두 앱의 `runtime` 폴더에 sherpa-onnx 2.0.4와 ONNX Runtime 1.28.2 공유 라이브러리가 들어갑니다. [빌드 도구](../crates/native-build/src/assets.rs)는 운영체제와 CPU에 맞는 파일을 받고 SHA-256을 대조합니다. Apple Silicon에서는 [sherpa-onnx-core 배포본](https://pypi.org/project/sherpa-onnx-core/2.0.4/#files)에서 네이티브 라이브러리 두 개만 추출합니다. Windows와 Ubuntu에는 [공식 공유 라이브러리 압축 파일](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.4)을 사용합니다.

WeSpeaker 팀이 VoxCeleb으로 학습한 모델을 sherpa-onnx용으로 변환했습니다. WeSpeaker의 [모델 라이선스 안내](https://github.com/wenet-e2e/wespeaker/blob/9ce7995648a281ba6ce6f4e7a33941672ef22779/docs/pretrained.md#model-license)는 VoxCeleb 사전 학습 가중치에 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)을 명시합니다. sherpa-onnx 코드에는 Apache 2.0, ONNX Runtime에는 MIT 라이선스가 적용됩니다. [배포본의 라이선스 원문 위치](../docs/third-party-notices.md#앱에-포함된-네이티브-구성-요소)를 참고하세요.

## 실행 규약과 제한

백그라운드 작업에서 `SpeakerEngine::open()`을 한 번 호출합니다. 세션 동안 `embed(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String>`을 재사용하고 종료 시 해제합니다. 사용 가능한 입력은 0.9~12초입니다.

- 짧거나 조용하거나 신호가 약해 판정할 수 없으면 `Ok(Vec::new())`를 반환합니다. 이때 화자 배정을 보류하고 런타임은 유지합니다.
- `Err`는 모델, 런타임 또는 통신 규약의 오류를 뜻합니다.

CPU 추론 스레드 수를 하나로 설정합니다. [통신 규약](../src/speaker_engine/inference.rs)은 PCM 요청과 응답의 크기를 제한하고 요청 ID를 대조합니다. 모델 로딩은 25초, 특징 추출은 5초로 제한합니다. 기한을 넘기거나 응답 형식이 잘못되면 해당 작업 프로세스를 다시 사용하지 않습니다.

세션이 끝나면 `Drop`이 작업 프로세스를 종료하고 회수합니다. macOS와 Linux에서는 화자 분석의 우선순위를 낮추고 코어 덤프를 끕니다. 작업 프로세스는 500밀리초마다 부모 프로세스 ID를 확인합니다. Windows에서는 작업 개체를 사용해 앱이 닫힐 때 자식 프로세스도 종료합니다.

## 검증 방법

기본 검사는 화자 모델을 받지 않습니다. [공통 준비](../docs/build.md#공통-준비)를 마친 뒤 `resources`로 라이브러리를 준비하면 실제 Silero VAD도 검사할 수 있습니다.

```sh
cargo test --locked --bin cue-thread speaker_engine::tests
cargo run --locked -p cue-native-build -- resources
cargo build --locked -p cue-thread
cargo test --locked --bin cue-thread live_detector_rejects -- --ignored
```

다음은 macOS·Linux에서 **화자 모델 약 26.5 MB를 별도 테스트 폴더에 설치**하는 예입니다. 테스트가 자식 프로세스로 실행할 앱의 절대 경로를 `CUETHREAD_TEST_EXECUTABLE`에 지정합니다. 기존 테스트 설치본이 있으면 `CUETHREAD_MODEL_HOME`을 그 위치로 바꾸고 `install`을 생략하세요.

```sh
export CUETHREAD_MODEL_HOME="$PWD/target/speaker-test/LocalModels"
export CUETHREAD_TEST_EXECUTABLE="$PWD/target/debug/cue-thread"
"$CUETHREAD_TEST_EXECUTABLE" --model-store "$CUETHREAD_MODEL_HOME" install speaker
"$CUETHREAD_TEST_EXECUTABLE" --model-store "$CUETHREAD_MODEL_HOME" verify speaker
cargo test --locked --bin cue-thread installed_runtime_round_trip_survives_rejected_clips -- --ignored
```

`verify speaker`는 파일 무결성을 확인합니다. 마지막 검사는 내장 음성으로 실제 특징 벡터가 유한한지, 무음이나 너무 짧은 입력을 거부한 뒤에도 같은 프로세스를 재사용할 수 있는지 확인합니다.

Windows PowerShell에서 같은 검사를 하려면 아래처럼 두 경로를 지정하세요. `install speaker`는 위와 같이 테스트 폴더에 화자 모델을 받습니다.

```powershell
$env:CUETHREAD_MODEL_HOME = Join-Path $PWD 'target\speaker-test\LocalModels'
$env:CUETHREAD_TEST_EXECUTABLE = Join-Path $PWD 'target\debug\cue-thread.exe'
& $env:CUETHREAD_TEST_EXECUTABLE --model-store $env:CUETHREAD_MODEL_HOME install speaker
& $env:CUETHREAD_TEST_EXECUTABLE --model-store $env:CUETHREAD_MODEL_HOME verify speaker
cargo test --locked --bin cue-thread installed_runtime_round_trip_survives_rejected_clips -- --ignored
```

### 공개 음성으로 화자 구분 검사

같은 터미널에서 아래 명령 중 하나를 실행하세요. [공개 음성 검사](../src/speaker_engine/benchmark.rs)는 실행할 때마다 `curl`로 공식 배포판의 WAV 14개를 메모리에 내려받아 파일별 SHA-256을 확인합니다. 각 음성의 최대 길이는 기본 12초이며 0.9초부터 12초까지 지정할 수 있습니다. PowerShell에서는 `$env:CUETHREAD_SPEAKER_CHECK_SECONDS = '4'`로 길이를 지정하고 첫 명령을 실행하세요.

```sh
cargo test --locked --bin cue-thread speaker_engine::benchmark::official_clips -- --ignored --nocapture
CUETHREAD_SPEAKER_CHECK_SECONDS=4 cargo test --locked --bin cue-thread speaker_engine::benchmark::official_clips -- --ignored --nocapture
```

실제 화자 세 명의 기준 음성 7개와 별도 검증 음성 7개로 가장 가까운 화자 후보와 동일·상이 화자 간 코사인 유사도 범위를 확인합니다. 반복 추론의 일관성과 입력 거부 후 모델 재사용도 검사합니다. 마이크를 녹음하거나 음성을 재생하지 않습니다.
