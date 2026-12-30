# CueThread 로컬 모델

앱에는 Rust 설치기, 음성 처리 라이브러리, 로컬 번역 서버와 Silero VAD가 들어 있습니다. 음성 인식과 번역 모델은 [모델 관리](../docs/guide.md#모델-관리)에서 선택한 뒤 받습니다. [화자 구분 모델](speaker.README.md)은 선택 사항입니다. 설치 목록 확인과 기기별 추천은 오프라인으로 동작하며 모델 파일의 전체 경로를 화면에 전달하지 않습니다.

[모델 목록과 업데이트](../docs/design/MODEL_REGISTRY.md)에서 운영체제별 구성, 새 후보의 검증 단계와 서명한 목록의 적용 조건을 확인할 수 있습니다. 기본 빌드는 내장 목록만 사용합니다.

## 개발용 실행 환경

[운영체제별 빌드 준비](../docs/build.md#공통-준비)를 마친 뒤 저장소 최상위 폴더에서 실행하세요. 첫 명령은 고정된 버전의 네이티브 라이브러리와 번역 서버를 `target/native-resources`에 준비합니다. 기존에 설치한 모델을 읽거나 모델 가중치를 내려받지 않습니다.

```sh
cargo run --locked -p cue-native-build -- resources
cargo build --locked -p cue-thread
```

| 기능 | macOS · Apple Silicon | Windows · Ubuntu |
|---|---|---|
| Qwen3-ASR | [Rust와 MLX](../src/recognizer/mlx.rs)로 4비트·8비트 가중치 처리 | [Rust CPU 실행기](../crates/qwen-cpu)로 BF16 가중치를 읽어 32비트 부동소수점으로 연산 |
| Whisper | whisper.cpp 1.8.3과 Metal | whisper.cpp 1.8.3과 CPU |
| Hy-MT3 | Metal을 사용하는 `llama-server` | CPU를 사용하는 `llama-server` |
| 음성 감지와 화자 구분 | sherpa-onnx와 ONNX Runtime | sherpa-onnx와 ONNX Runtime |

개발용 실행 파일은 기본적으로 `target/debug/cue-thread`이며 Windows에서는 `.exe`가 붙습니다. 배포 앱은 macOS에서 `Contents/Resources`를, Windows와 Ubuntu에서 실행 파일 옆 `resources`를 사용합니다. [빌드와 배포](../docs/build.md)에서 패키지 검사 방법을, [외부 자료와 라이선스](../docs/third-party-notices.md)에서 버전과 고지 위치를 확인할 수 있습니다.

## Whisper 중간 모델 비교

**모델 선택 → 전체 모델 → 음성 인식**에서 `Whisper`를 검색하세요. **설치된 구성만**을 끄면 설치 전 모델도 보입니다. Small Q5_1과 Large v3 Turbo Q8_0 사이에 Small Q8_0, Medium Q5_0, Large v3 Turbo Q5_0이 있습니다. 세 모델은 Hy-MT3 1.8B Q4_K_M과 Q8_0 중 하나를 선택해 검사할 수 있습니다.

**다운로드 후 검사**는 모델을 받고 내장 음성으로 인식과 번역을 확인합니다. 이미 설치했다면 **성능 측정**을 누르세요. 결과를 확인하고 **이 구성 사용**을 눌러야 기본 구성이 바뀝니다. 시험용 모델의 파일은 앱에 포함되지 않으며 자동으로 다운로드하거나 추천하지 않습니다.

## 모델 저장과 복구

[기본 카탈로그](catalog.json)는 구성별 모델과 각 파일의 크기, SHA-256, 다운로드 주소를 지정합니다. Windows와 Linux에서는 [CPU용 목록](portable_catalog.json)을 적용해 Qwen3-ASR 가중치를 바꾸고 Apple Silicon 전용 구성을 제외합니다. [카탈로그](../src/catalog.rs)는 앱을 빌드할 때 실행 파일에 포함됩니다. 여러 구성에서 쓰는 같은 모델은 한 번만 받습니다.

| 운영체제 | 기본 저장 위치 |
|---|---|
| macOS | `~/Library/Application Support/CueThread/LocalModels` |
| Windows | `%LOCALAPPDATA%\CueThread\LocalModels` |
| Linux | `$XDG_DATA_HOME/CueThread/LocalModels`, 절대 경로가 설정되지 않았으면 `~/.local/share/CueThread/LocalModels` |

[저장 위치를 변경](../docs/guide.md#모델을-외장-ssd에-저장하려면)하면 앱이 새 위치의 `CueThread Models` 폴더로 모델을 복사하고 검사한 뒤 새 위치를 기록합니다. 원본은 남겨 둡니다. 테스트용으로는 `CUETHREAD_MODEL_HOME`에 모델 폴더의 절대 경로를 지정하세요. 이 변수나 기존 화자 모델용 `CUETHREAD_SPEAKER_HOME`이 설정된 동안은 앱에서 저장 위치를 바꿀 수 없습니다.

- **목록 확인**은 파일 크기와 설치 명세를 조회합니다. 크기가 같은 손상은 **설치 확인**에서 SHA-256을 대조해야 찾을 수 있습니다. 검증에 실패한 파일은 설치 목록에서 제외합니다.
- **다운로드**는 [Rust 설치기](../crates/model-store/src/transfer.rs)가 공개 HTTPS 주소에서 필요한 파일만 받습니다. 설치할 파일이 있으면 남은 전송량에 작업 공간 64 MiB를 더한 여유 공간이 필요합니다. 중단된 파일은 HTTP Range로 이어받습니다. 서버가 전체 파일을 보내면 해당 파일을 처음부터 다시 받습니다.
- **설치와 복구**는 같은 저장 위치의 `partial`에서 파일을 검증한 뒤 `components`로 옮깁니다. 모델 파일을 교체하다 중단되면 다음 설치 작업에서 잠금을 얻은 뒤 복구합니다. 번역 중 **다운로드만**을 선택하면 전송한 파일을 임시 폴더에 두고 번역을 마친 뒤 검증합니다.
- **설치 후 사용**은 내장 음성의 인식과 번역을 검사한 뒤 `selection.json`을 원자적으로 갱신합니다. 새 구성의 지연이 예상되면 기존 구성을 유지할 수 있습니다. 선택이 바뀌면 작업 프로세스는 최신 설치 목록에서 모델을 찾습니다.
- **설치한 모델 → 모델 삭제…**에서 음성 인식, 번역, 화자 구분 파일을 각각 선택합니다. 선택한 파일이 여러 구성에 쓰이면 영향을 받는 구성을 모두 표시합니다. 설치기는 쓰기 잠금 안에서 파일과 선택 상태를 다시 확인합니다. 같은 이름으로 파일을 교체했거나 사용 중인 구성이 바뀌면 새로 확인해야 합니다. 목록 밖의 파일과 번역 기록은 유지합니다.
- 성능 검사는 음성 인식과 번역 파일 두 개의 설치 상태에 연결됩니다. 같은 모델을 다시 받아도 이전 파일의 검사 통과 기록으로 자동 적용하지 않습니다.

## 터미널에서 설치 확인

일반 설치와 삭제는 앱에서 진행하세요. 아래 예시는 macOS·Linux에서 개발용 모델 폴더를 지정하고 설치 목록을 확인합니다. Windows PowerShell에서는 `$env:CUETHREAD_MODEL_HOME = Join-Path $PWD 'target\model-test\LocalModels'`로 같은 위치를 지정할 수 있습니다.

```sh
export CUETHREAD_MODEL_HOME="$PWD/target/model-test/LocalModels"
app="$PWD/target/debug/cue-thread"
"$app" --model-report
"$app" --model-store "$CUETHREAD_MODEL_HOME" scan
```

`--model-report`는 설치 상태와 컴퓨터 사양에 따른 추천을 표시합니다. `active`는 설치 시 선택한 기본 구성이고 `assessed`는 앱에서 따로 선택한 번역 모델까지 반영한 구성입니다. `CUETHREAD_MODEL_HOME`을 지정하면 앱에서 저장한 번역 모델 선택을 불러오지 않습니다. `--target en|ko`, `--recognition auto|en|ko`, `--inputs 1|2`로 실제 사용 조건에 맞는 기록을 확인하세요. 입력 수의 기본값은 1입니다. 내장 속도 검사는 입력 하나만 사용합니다.

`--model-store`는 앱 내부의 설치 작업을 직접 실행하는 개발용 명령입니다. 첫 인자는 저장 위치의 절대 경로입니다. 표준 출력에는 진행 상태와 마지막 목록이 JSON 한 줄씩 표시되며 내부 목록에는 로컬 경로가 포함될 수 있습니다.

아래 첫 명령은 **Whisper Large v3 Turbo Q8과 Hy-MT3 1.8B Q8을 내려받습니다.** 설치기가 두 모델의 파일을 준비하면 앱에서 사용할 구성은 별도로 선택합니다. 이미 설치한 구성이라면 첫 명령을 생략하세요.

```sh
"$app" --model-store "$CUETHREAD_MODEL_HOME" install turbo_hy18q8
"$app" --model-store "$CUETHREAD_MODEL_HOME" verify turbo_hy18q8
"$app" --benchmark-installed turbo_hy18q8
```

`verify`는 파일을 검사합니다. `--benchmark-installed`는 설치 파일을 검증하고 내장 음성으로 인식과 번역을 측정해 이 컴퓨터에 결과를 저장합니다. 두 명령 모두 다운로드와 모델 전환 없이 실행됩니다. 시험용 구성은 검사를 통과해도 자동 추천에서 제외됩니다.

`--activate-installed`는 검사를 통과하면 **해당 저장 위치에서 사용할 구성을 변경합니다.** 유효한 검사 결과가 있으면 재사용합니다. 검사가 보류되거나 경고를 확인해야 하면 기존 선택을 유지하고 오류를 반환합니다. 앱에서 검사 결과를 확인하세요. 구성을 변경한 뒤에는 준비 상태, 예문 번역, 음성 입력부터 자막까지의 동작을 순서대로 확인합니다.

```sh
"$app" --activate-installed turbo_hy18q8
"$app" --model-status
"$app" --check-local-translation
"$app" --replay-pcm support/sample.pcm
```

## 기기별 모델 추천

설치 목록에는 현재 플랫폼에서 사용할 수 있는 모든 조합이 들어갑니다. 기본 구성은 `light`, `balanced`, `efficient`, `accurate`, `advanced`, `maximum`입니다. `recommended`와 `reason`에는 사양과 유효한 검사·사용 기록에 따른 추천 한 개와 그 근거를 담습니다. 빠른 전환을 할 때마다 `comparison_defaults`에서 출발해 추천과 현재 선택을 포함한 최대 네 개의 구성을 `tiers`에 넣습니다.

`available_memory`와 `resource_warning`은 마지막 분석 시점의 상태입니다. `memory_bytes`는 구성별 여유 메모리 기준입니다. `test_first`가 참인 새 구성은 검사와 적용을 분리합니다. 검사 기준이 전체 메모리를 넘으면 `test_blocked`가 참이 되어 검사와 새 설치를 제한합니다. 기존 선택과 기본 구성으로 돌아가는 기능은 유지합니다. `trial`은 지금 추가로 검사할 수 있는 조합입니다. 값이 비어도 기존 추천과 사용자 선택은 유지됩니다.

[기기별 모델 추천과 검증](../docs/design/DEVICE_RECOMMENDATIONS.md)에 Apple Silicon과 CPU 전용 환경의 자원 기준, 실제 기기에서 측정한 지연과 재현 방법을 정리했습니다. 계산은 [기기 정책](../src/device.rs)과 [추천 순서](../src/device/recommendation.rs)가 담당합니다.

내장 음성의 길이에 비해 인식 연산이 오래 걸리거나 첫 번역이나 최종 번역이 늦으면 `slow`에 기록합니다. 시간 한도의 80%에 도달하면 `limited`로 표시해 자동 추천에서 제외합니다. 더 큰 조합에서 같은 지연이 예상되면 해당 조합도 실측 전까지 제외합니다.

기기 특성, 앱 버전, 플랫폼, 샘플, 구성 파일 해시와 검사 방식 버전에 따라 측정값을 재사용합니다. 추론 방식이나 저장하는 시간값과 `slow`의 판정 규칙이 바뀌면 `src/setup.rs`의 `BENCHMARK_REVISION`을 올립니다. 키가 없거나 달라지면 측정값만 무효화합니다. 기존 선택, 모델과 세션 기록은 유지합니다.

## 추론과 스트리밍

[음성 인식 작업 프로세스](../src/recognizer.rs)는 같은 앱 실행 파일을 `--recognizer`로 실행합니다. 모델 폴더에 `model.bin`이 있으면 Whisper를 사용합니다. Qwen3-ASR은 해당 플랫폼용 설정과 가중치를 읽습니다. 인식 과정에서 모델을 갱신하거나 임시 음성·전사 파일을 만들지 않습니다.

1. `stream_start_for(channel)`로 발화를 시작합니다. 시스템 소리 0번과 마이크 1번은 가중치를 공유하고 인식 상태를 따로 유지합니다.
2. `stream_append_for(channel, pcm, finish, behind)`에 시간순으로 16 kHz 모노 S16LE 음성을 한 번에 최대 1초씩 전달합니다. `behind`는 입력 처리가 밀렸는지 나타냅니다. 갱신 시점 전에는 빈 결과나 직전 결과가 나올 수 있습니다.
3. 발화가 끝나면 `finish`를 설정해 남은 음성을 처리합니다. 마지막 패킷은 비어 있어도 됩니다. 발화를 버릴 때는 `stream_discard_for(channel)`을 호출합니다.

[macOS의 Qwen3-ASR](../src/recognizer/streaming.rs)은 처음에 500밀리초 무음으로 예열합니다. 기본 갱신 간격은 500밀리초이며 입력 처리가 밀리면 간격을 늘릴 수 있습니다. [Whisper와 CPU용 Qwen3-ASR](../src/recognizer/windowed.rs)은 첫 1초가 모이면 인식을 시도하고 이후 처리 시간에 따라 1~4초 간격으로 중간 결과를 갱신합니다. 별도 재인식 요청은 최대 30초의 음성을 받습니다.

`StreamTranscript.text`는 현재 발화 전체의 후보입니다. `stable_text`는 현재 후보의 앞부분과 일치하는지 확인한 값이며 발화가 끝나기 전에는 바뀔 수 있습니다. `is_final`은 발화 종료를 뜻합니다. 인식 작업 프로세스가 종료되면 두 채널의 상태가 모두 사라지므로 사용하던 채널을 다시 시작해야 합니다.

[로컬 번역](../src/models/hy/transport.rs)은 앱이 시작한 [llama-server](https://github.com/ggml-org/llama.cpp/blob/1579b02545274244eb159d204218d8dfab37baf0/tools/server/README.md)에 현재 원문과 앞 문장 최대 세 개를 전달할 수 있습니다. 서버는 `--offline`으로 실행하고 웹 UI와 로그는 끕니다. macOS와 Linux에서는 사용자 전용 임시 폴더의 Unix 소켓을, Windows에서는 `127.0.0.1`의 임시 포트를 사용합니다. 연결할 때마다 상대 프로세스가 앱이 시작한 서버인지 확인하고 번역 요청에는 서버를 시작할 때 생성한 임의의 인증 키를 사용합니다.

## 중단과 검증

[음성 인식](../src/models.rs)의 모델 로딩과 요청별 제한 시간은 macOS에서 각각 90초와 40초, Windows와 Linux에서 180초와 120초입니다. 번역 서버 준비에는 최대 80초, [기본 번역 요청](../src/models/hy/style.rs)에는 20초를 둡니다. 중단하거나 다시 시작하면 작업 세대 번호가 바뀝니다. 응답을 기다리는 동안 취소 여부를 확인하고 실패한 프로세스를 정리해 이전 응답이 새 요청에 섞이지 않게 합니다.

`Models::stop()`은 로드한 인식 작업 프로세스와 번역 서버를 해제합니다. [프로세스 관리 코드](../src/runtime_process.rs)는 macOS와 Linux에서 전용 프로세스 그룹에 종료를 요청하고 필요하면 강제 종료합니다. Windows는 작업 개체를 사용합니다.

다음 검사는 모델을 내려받지 않습니다. 설치기 단위 테스트와 실제 실행 파일의 설치 명령, 음성 인식과 번역 코드를 검사합니다.

```sh
cargo test --locked -p cue-model-store
cargo test --locked --test model_install
cargo test --locked --bin cue-thread recognizer::tests
cargo test --locked --bin cue-thread models::
```

실제 가중치를 쓰는 검사는 기본 실행에서 제외됩니다. 위에서 설치한 `turbo_hy18q8`을 쓰는 예입니다. `CUETHREAD_TEST_ASR`에는 `model.bin`이 들어 있는 폴더를, `CUETHREAD_TEST_GGUF`에는 번역 파일의 절대 경로를 지정하세요.

```sh
CUETHREAD_TEST_ASR="$CUETHREAD_MODEL_HOME/components/turbo" \
  cargo test --locked --bin cue-thread bundled_recognizer -- --ignored
CUETHREAD_TEST_GGUF="$CUETHREAD_MODEL_HOME/components/hy18q8/Hy-MT3-1.8B-Q8_0.gguf" \
  cargo test --locked --bin cue-thread catalog_auth_glossary_and_parent_pipe -- --ignored
```

첫 검사는 내장 음성의 일괄 인식과 두 입력의 스트리밍 상태를 확인합니다. 같은 방법으로 해당 플랫폼에 맞는 Qwen3-ASR 폴더도 지정할 수 있습니다. 둘째 검사는 인증 없는 번역 요청 거부, 용어집 적용과 부모 프로세스의 파이프가 닫힌 뒤 서버 종료를 확인합니다.
