# CueThread 빌드와 배포

## 공통 준비

빌드할 운영체제에서 Rust 1.89 이상과 Cargo, Git, curl, CMake 3.20 이상, C++ 빌드 도구를 준비하세요. 운영체제별 준비 사항은 아래 각 절에 있습니다. 모든 명령은 CueThread 저장소 최상위 폴더에서 실행합니다.

처음 한 번 [llama.cpp](https://github.com/ggml-org/llama.cpp/tree/1579b02545274244eb159d204218d8dfab37baf0)를 고정된 커밋으로 받습니다. 이미 받아 둔 소스를 쓰려면 `CUETHREAD_LLAMA_SOURCE`에 그 저장소의 경로를 지정하세요. 커밋이 다르거나 작업 폴더에 수정한 파일 또는 추적되지 않는 파일이 있으면 빌드가 중단됩니다.

~~~sh
git clone https://github.com/ggml-org/llama.cpp.git target/asr/llama
git -C target/asr/llama checkout --detach 1579b02545274244eb159d204218d8dfab37baf0
cargo fetch --locked
~~~

기본 Cargo 명령은 앱만 대상으로 합니다. 설치기, 빌드·배포 도구, 음성 인식 등 모든 패키지와 선택 기능을 검사한 뒤 공개 앱의 기본 설정도 따로 검사하세요.

~~~sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo test --locked -p cue-thread
~~~

각 플랫폼의 패키징 스크립트는 [Rust 빌드 도구](../crates/native-build/src/main.rs)로 번역 서버와 음성 처리 라이브러리를 준비합니다. 첫 빌드에서 [버전과 SHA-256이 고정된 파일](../crates/native-build/src/assets.rs)을 내려받습니다. 음성 감지용 Silero VAD는 저장소에 포함됩니다. 사용자 데이터나 별도 설치하는 인식·번역·화자 모델은 빌드에 필요하지 않습니다.

개발용 실행 파일과 라이브러리만 필요하면 다음 명령을 사용하세요.

~~~sh
cargo run --locked -p cue-native-build -- resources
cargo build --locked -p cue-thread
~~~

- `resources`의 기본 출력은 `target/native-resources`입니다. `--output`에는 새 폴더나 이 용도로만 쓰는 폴더를 지정하세요. 개발용 실행 파일과 테스트는 기본 출력 위치를 찾습니다.
- `CMAKE`로 실행 파일 경로를, `BUILD_JOBS`로 CMake의 병렬 작업 수를 지정합니다. 기본값은 4입니다.
- 기본 캐시는 `target/native-build`입니다. `CUETHREAD_NATIVE_CACHE`로 신뢰할 수 있는 전용 폴더를 지정할 수 있습니다. 내려받은 파일은 다시 쓸 때도 해시를 검사합니다. `CUETHREAD_REBUILD_RUNTIME=1`로 다시 컴파일할 수 있습니다.
- 첫 빌드를 마친 뒤 `CUETHREAD_BUILD_OFFLINE=1`을 설정하면 네이티브 자료를 캐시에서만 읽습니다. Cargo에도 `CARGO_NET_OFFLINE=true`를 설정하세요. Windows 설치 파일과 ZIP을 만들 때는 WebView2 설치 도구를 별도로 내려받습니다.

## Mac 빌드

Apple Silicon Mac에서 macOS 26 SDK가 포함된 Xcode를 사용하세요.

유효한 Developer ID Application 인증서가 하나면 자동으로 사용합니다. 여러 개라면 `CUETHREAD_SIGN_IDENTITY`에 사용할 인증서의 SHA-1 지문을 지정하세요. 인증서가 없거나 값이 `-`이면 임시 서명하므로 업데이트 때 권한을 다시 요청할 수 있습니다. 같은 팀과 번들 ID를 유지하세요. 임시 서명에서 전환한 후 첫 실행에서는 시스템 오디오와 마이크를 각각 다시 허용해야 할 수 있습니다. 이 로컬 빌드는 공증하지 않습니다.

~~~sh
xcrun swift -suppress-warnings tests/ui/test_setup.swift --wk
xcrun swift -suppress-warnings tests/ui/test_flow.swift
xcrun swift -suppress-warnings tests/ui/test_controls.swift --wheel
CUETHREAD_APP_OUTPUT=dist/CueThread.app bash support/build-app.sh
open dist/CueThread.app
~~~

`build-app.sh`는 `resources`를 실행하고 새 폴더에 릴리스 앱을 만듭니다. 라이브러리, 번역 서버, 앱에 차례로 서명합니다. 서명 검사와 `verify-macos`를 모두 통과한 앱을 기본 경로인 `dist/CueThread.app`이나 `CUETHREAD_APP_OUTPUT`에 지정한 경로로 옮깁니다. 기존 앱을 다시 검사하려면 다음 두 명령을 실행하세요.

~~~sh
codesign --verify --deep --strict dist/CueThread.app
cargo run --locked -p cue-native-build -- verify-macos --output dist/CueThread.app
~~~

배포 전에는 빈 모델 폴더로 실행 파일의 목록을 읽어 선택 화면을 확인합니다. 아래 검사는 앱에 포함된 화면 파일을 현재 소스와 대조한 뒤 Whisper 5종과 각 모델의 Hy-MT3 1.8B Q4·Q8 조합을 미리 봅니다. 모델을 내려받거나 선택을 저장하지 않습니다.

~~~sh
app=dist/CueThread.app/Contents/MacOS/CueThread
report_dir=$(mktemp -d)
CUETHREAD_MODEL_HOME="$report_dir/Models" CUETHREAD_SPEAKER_HOME="$report_dir/Speaker" \
  "$app" --model-report --target ko --recognition auto > "$report_dir/fresh.json"
xcrun swift -suppress-warnings tests/ui/test_setup.swift --wk --reports="$report_dir" --fresh-only --executable="$app"
~~~

모델 준비와 실제 한국어 출력은 터미널에서도 확인할 수 있습니다.

`--benchmark-installed accurate`는 설치된 ‘정확도 우선’ 구성을 내장 음성으로 측정하고 추천에 쓸 결과를 이 기기에 저장합니다. 사용 중인 모델은 바꾸지 않습니다.

~~~sh
dist/CueThread.app/Contents/MacOS/CueThread --model-report
dist/CueThread.app/Contents/MacOS/CueThread --model-status
dist/CueThread.app/Contents/MacOS/CueThread --benchmark-installed accurate
dist/CueThread.app/Contents/MacOS/CueThread --check-local-translation
~~~

### 로컬 음성 처리 지연 비교

같은 실행 파일과 모델에서 입력 알림 방식만 바꿔 비교할 수 있습니다. FFmpeg와 공개 테스트 음원을 준비하고, 다른 모델 검사는 잠시 멈춰 주세요. 결과에는 원문과 번역문이 포함됩니다. 매번 새 결과 폴더를 사용하세요.

~~~sh
app=dist/CueThread.app/Contents/MacOS/CueThread
CUETHREAD_EXPERIMENT_AUDIO_WAKE=poll "$app" --eval-meeting english.wav --recognition en --target ko --out .local/poll-en
"$app" --eval-meeting english.wav --recognition en --target ko --out .local/event-en
~~~

한국어 음원은 `--recognition ko --target en`으로 두 실행의 순서를 바꿔 확인하세요. 기본 방식은 새 오디오가 도착할 때 인식 작업자를 깨웁니다. `poll`은 35ms마다 입력을 확인합니다.

- `summary.json`의 `audio.asr_read_wait`는 각 오디오 묶음이 버퍼에 들어간 뒤 인식 작업자가 끝까지 읽기 시작할 때까지의 대기 시간입니다. 모델 준비와 앞선 연산으로 밀린 시간도 포함합니다. 밀리초 미만은 버리므로 0은 1ms 미만입니다. 마이크는 `microphone_audio.asr_read_wait`에서 확인합니다.
- 실제 첫 번역과 최종 지연은 `caption_latency`에서 확인하세요. 입력 대기가 짧아져도 첫 번역이 빨라지는지는 별도로 측정해야 합니다.
- `completed`와 `asr_drained`가 참이고 `caption_dropped`, `overwritten_unconsumed_samples`, `unavailable_reads`가 모두 0인지 확인하세요. `captions.jsonl`의 원문, 번역, 경고, 시작·종료 시각도 비교하세요.

### 개인용 CLI 번역 실험

macOS에서 `private-cli`를 켜고 직접 빌드하면 **실험실**에서 외부 번역을 사용할 수 있습니다. 기본 빌드와 배포판에는 이 기능이 없습니다. 먼저 [기기의 음성 인식과 한국어 번역 모델](guide.md#모델-관리)을 준비하고, 사용할 공식 CLI에서 로그인하세요.

~~~sh
cargo test --locked --features private-cli
CUETHREAD_APP_OUTPUT=.local/private/CueThread.app CUETHREAD_SIGN_IDENTITY=- \
  bash support/build-app.sh --features private-cli
.local/private/CueThread.app/Contents/MacOS/CueThread
~~~

#### 음성 인식 및 번역

Codex Live는 한 세션에서 음성을 받아 원문과 번역문을 돌려줍니다. 개인용 빌드에서만 사용합니다. 공식 Codex CLI에 유료 ChatGPT 계정으로 로그인하고, 아래 명령으로 별도 Python 환경을 만든 뒤 앱을 다시 여세요. 공개 빌드와 로컬 번역에는 이 환경이 필요하지 않습니다.

~~~sh
live="$HOME/Library/Application Support/CueThread/Live"
uv venv --python 3.12 "$live"
uv pip install --python "$live/bin/python" 'aiortc==1.17.2'
~~~

1. 상단에서 한국어 또는 영어를 선택합니다. 원문도 보려면 설정에서 **번역문 + 원문**을 선택하세요.
2. 모델 메뉴의 **실험실**에서 **Codex Live**를 선택하고 이번 세션에 음성을 보낼지 확인합니다.
3. 시스템 소리 또는 계속 켜진 마이크 중 하나를 선택하고 **번역 시작**을 누릅니다. 연결이 끝난 뒤 선택한 입력의 음성이 OpenAI로 전송됩니다. 로컬 녹음 옵션을 꺼도 음성은 전송됩니다. 등록한 용어는 전송하지 않습니다.
4. 중지하면 오디오 입력을 멈추고 남은 번역을 기다린 뒤 기기 번역으로 돌아갑니다. 연결 오류가 발생하면 받은 자막만 남깁니다. 다음 세션에 사용하려면 다시 허용하세요.

구독 계정의 사용 한도가 적용됩니다. API 키 인증과 확인되지 않은 요금제는 거부합니다. 이 경로에서는 화자 구분과 누르고 말하기를 사용할 수 없습니다. 원문과 번역문의 문장 경계가 다르거나 말끝이 누락될 수 있습니다.

공개 음원으로 실행 경로를 확인하려면 1~60초 길이의 16kHz 모노 s16le PCM 파일을 준비하세요. 아래 테스트는 지정된 음성을 외부로 전송합니다. 영어 음원은 목표 언어를 `ko`로 바꾸세요.

~~~sh
CUETHREAD_PUBLIC_PCM=/path/to/public-korean.pcm CUETHREAD_LIVE_TARGET=en \
  cargo test --locked --features private-cli public_live_replay -- --ignored
~~~

이미 번역 대상으로 선택한 언어로 말하면 Codex가 번역문을 보내지 않을 수 있습니다. 이때 앱은 원문이 해당 언어로 판단되면 그대로 표시합니다. 한 문장 안에서 두 언어가 섞이거나 쉬지 않고 언어가 바뀌면 구분이 어려울 수 있습니다.

공개 테스트 음원에서 따로 수집한 이벤트는 Codex에 다시 연결하지 않고 재생할 수 있습니다. 한 줄에 경과 시간(초), 공백, 브리지 이벤트를 기록하세요. 아래는 영어를 한국어로 번역한 예시입니다.

~~~text
0.32 {"event":"delta","role":"user","text":"Hello."}
0.87 {"event":"delta","role":"assistant","text":"안녕하세요."}
~~~

~~~sh
CUETHREAD_LIVE_TARGET=ko CUETHREAD_LIVE_LOGS=/path/to/public-english.log \
  cargo test --locked --features private-cli replay_public_transcripts -- --ignored --nocapture
~~~

이 검사는 표시 중인 자막과 저장된 자막에서 공백을 제외한 원문과 번역문이 보존되는지 확인합니다. 문장별 의미가 맞는지는 출력된 원문과 번역문을 직접 대조하세요. 출력에 전문이 포함되므로 공개 가능한 자료만 사용하세요.

#### Codex Live 양방향 평가

macOS에서 [공개 평가 목록](../tests/fixtures/live_public.json)의 한국어 기술 발표 10개와 영어 기술·일반 회의 10개를 사용합니다. 목록의 `video`는 YouTube 동영상 ID입니다. 각 `start_ms`부터 18초를 16kHz 모노 PCM16 WAV로 준비해 `<id>.wav`로 저장하세요. 오디오는 저장소에 포함하지 않습니다.

~~~sh
# 기존 이벤트만 재생합니다. Codex에 연결하지 않습니다.
python3 tests/live_benchmark.py .local/public-run

# 아래 명령은 새 폴더에 기록하며 선택한 공개 음성을 Codex Live에 전송합니다.
python3 tests/live_benchmark.py .local/new-run --send-public-audio .local/public-wav \
  --only k6y_lR3yjg7k p08
~~~

`--only`를 생략하면 20개 모두 사용합니다. 전송 전에 선택한 모든 파일의 형식과 첫 18초의 PCM 해시를 검증합니다. 계정 연결과 오디오 전송은 앱의 구독 전용 경로를 사용합니다. 완료된 로그는 `<id>.log`, 미완료 로그는 `<id>.partial`로 남습니다.

결과는 번역 대상 언어별로 나옵니다. `connect_ms`는 앱의 번역 시작 요청부터 공개 음원 재생 직전까지 걸린 시간입니다. `from_start_source_ms`와 `from_start_target_ms`는 연결 준비를 포함한 첫 원문·번역 수신 시간입니다. 연결 기록이 없는 이전 로그는 이 지표에서 제외하고 `missing`에 집계합니다.

`source_ms`와 `target_ms`는 재생 시작부터 원문과 번역문에서 처음으로 문자나 숫자를 받을 때까지의 시간입니다. 연결 시간은 제외하고 음원 앞의 무음은 포함합니다. `first_caption_ms`는 같은 언어를 그대로 표시한 경우도 포함한 자막 생성 시점입니다. 화면이 실제로 그려지는 시간은 측정하지 않습니다.

`same`은 원문과 번역문에 각각 한 행에서만 검출된 표현이 같은 행에 있는 경우입니다. `split`은 서로 다른 행, `ambiguous`는 여러 행에서 발견된 경우, `missing`은 한쪽 이상에서 찾지 못한 경우입니다. `#`으로 시작하는 항목은 숫자 검사에 포함합니다. 이 지표만으로 문장 정렬 정확도나 번역 품질을 판단할 수 없습니다. 긴 행과 반복 표현, `script_review`로 표시된 언어 혼입 후보는 원음 및 자막과 대조하세요.

`target_cues_ms`는 최종 자막에서도 확인되는 핵심 표현이 번역 스트림에 한 번만 나타나고 이후에도 유지되기 시작한 시점입니다. 중간에 사라졌다가 다시 나오면 마지막으로 나타난 시점을 씁니다. 두 실행을 비교할 때 `target_cues`는 양쪽에서 모두 측정할 수 있는 표현만 짝지어 집계합니다. 누락이나 중복으로 제외한 수는 `excluded`에서 확인하세요. 한 음원에서 여러 표현을 측정할 수 있으며, 이 시각은 음원 시작 기준입니다.

두 실행의 로그가 있으면 다음 명령으로 같은 음원끼리 비교합니다. 이 명령은 오디오를 전송하지 않습니다.

~~~sh
python3 tests/live_benchmark.py .local/new-run --baseline .local/public-run --only k6y_lR3yjg7k p08
~~~

`comparison`에서 `all`은 전체, `ko`와 `en`은 번역 대상 언어별 결과입니다. `median_delta_ms`는 음원별로 새 시간에서 기존 시간을 뺀 값의 중앙값입니다. 음수일수록 빨라진 것입니다. 어느 한쪽이라도 시간이 없으면 해당 지표의 양쪽 집계에서 빼고 `excluded`에 기록합니다. `changed_checks`에서 표현 검출 결과가 바뀐 사례를 확인할 수 있습니다.

#### 텍스트 번역용 CLI 찾기와 연결

한국어로 번역할 때 상단 모델 메뉴에서 **실험실**을 열고 **텍스트 번역**이 보이면 선택하세요. 연결 화면에는 설치 여부와 관계없이 세 서비스가 같은 순서로 표시됩니다.

| 서비스 | 실행 파일 | 모델과 추론 수준 |
|---|---|---|
| [Codex](https://developers.openai.com/codex/config-reference/) | `codex` | CLI가 알려 준 모델과 수준을 표시합니다. 장기 실행용 `persistent`는 선택할 수 없습니다. |
| [Claude Code](https://code.claude.com/docs/en/model-config) | `claude` | Sonnet·Opus·Haiku 별칭(설치된 CLI가 가리키는 최신 모델)에 낮음부터 최대까지 다섯 수준을 표시합니다. 실제 사용 범위는 계정에 따라 다릅니다. |
| [Antigravity CLI](https://antigravity.google/docs/cli/headless/) | `agy` | 독립 실행형 CLI의 `agy models`에서 모델과 추론 수준을 가져옵니다. |

설치된 CLI를 버전과 관계없이 그대로 사용합니다. CLI가 자동으로 업데이트돼도 다시 연결할 필요가 없습니다. 앱과 CLI의 실행 옵션이 맞지 않으면 둘 다 업데이트하라는 안내가 표시됩니다. Claude Code는 설치본이 바뀐 뒤 처음 연결할 때 네트워크를 막은 채로 한 번 실행해, 번역용 설정에서 도구와 MCP 서버가 하나도 켜지지 않는지 확인합니다.

앱을 열거나 **다시 찾기**를 누르면 `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`에서 세 실행 파일을 찾아 서명을 확인합니다. 이때 CLI를 실행하거나 로그인 정보를 읽지 않습니다.

<img src="guide/private-discovery.png" width="410" alt="실험실에서 지원하는 세 CLI의 설치 상태와 연결 버튼을 확인하는 화면.">

서명이 확인된 CLI 옆에 **연결**이 표시됩니다. 누르면 서명을 다시 검사하고 로그인 상태와 모델 목록을 확인합니다. 이때 자막은 보내지 않습니다. 다른 서비스를 추가하거나 연결을 끊으려면 **연결 관리**를 여세요. 로그인 오류가 나면 공식 CLI에서 다시 로그인하세요. CueThread에 키나 토큰을 입력할 필요가 없습니다.

**연결 중…**이 끝나면 모델 목록이 열리거나 해당 서비스 아래에 오류와 **다시 연결**이 표시됩니다. Antigravity는 로그인한 뒤에도 Google에서 별도 확인을 요청할 수 있습니다.

| 표시된 상태 | 터미널에서 할 일 |
|---|---|
| 로그인 필요 | `agy login`으로 로그인하고 `agy login --status`로 확인합니다. |
| Google 계정 확인 필요 | `agy models`를 실행하고 Google의 안내를 따릅니다. |

터미널에 모델 목록이 표시되면 앱에서 **다시 연결**을 누르세요. 계정 확인 링크나 코드를 앱에 입력할 필요가 없습니다.

다시 찾을 때 연결한 CLI를 확인할 수 없으면 그 서비스의 모델 목록을 숨기고 자동 번역을 중단합니다. 설치를 확인한 뒤 **연결 관리**에서 다시 찾을 수 있습니다. 자동 번역은 직접 다시 켜야 합니다.

<img src="guide/private-live.png" width="410" alt="실시간 자막 탭에서 기기의 음성 인식 모델과 번역 모델을 확인하는 화면.">
<img src="guide/private-picker.png" width="410" alt="실험실에서 연결한 서비스의 모델을 고르는 화면. 모델 목록은 테스트용 예시입니다.">

#### 보낼 문장 선택

**실험실**에서 모델을 고르고 **추론 수준**과 번역 방식을 확인하세요. 기본 방식은 **선택한 문장 재번역**입니다. **보통**을 지원하는 모델은 이 수준으로 시작합니다. 앱을 닫을 때까지 모델별로 마지막에 고른 수준을 기억합니다.

| 번역 방식 | 확인 버튼 | 영어 원문을 보내는 시점 |
|---|---|---|
| 선택한 문장 재번역 | **선택한 문장만 허용** | 기기에서 번역을 계속합니다. 확정된 자막에서 **Codex로 다시 번역**처럼 서비스 이름이 표시된 버튼을 누를 때만 그 문장을 보냅니다. |
| 새 문장 자동 번역 | **자동 번역 켜기** | 켠 뒤 시작한 발화의 영어 원문이 확정되면 선택한 모델이 바로 번역합니다. 이 문장의 기기 번역은 생략합니다. |

<img src="guide/private-consent.png" width="410" alt="추론 수준과 번역 방식을 고르고 전송 정보를 확인하는 화면.">

두 방식 모두 음성 인식은 기기에서 처리합니다. 외부 서비스에는 확정된 영어 원문을 한 문장씩 보냅니다. 음성, 이전 자막, 용어집은 보내지 않습니다. 로그인한 계정의 사용 한도가 적용됩니다. 자세한 내용은 **전송 정보**를 펼쳐 확인하세요.

수동 재번역을 허용한 서비스에서는 모델 이름을 눌러 바로 전환할 수 있습니다. **재번역 완료**로 표시된 문장은 같은 모델에 다시 보내지 않습니다.

자동 번역 중에는 상단에 외부 서비스와 모델이 표시됩니다. 다른 모델의 설정을 열어도 기존 모델로 자동 전송이 계속됩니다. 새 모델로 자동 번역하려면 **자동 번역 켜기**를 다시 누르세요.

- CLI가 다른 요청을 처리하는 동안 확정된 문장과 한글 등 다른 문자가 섞인 문장은 기기에서만 번역합니다. 나중에 자동으로 보내지 않습니다.
- 응답이 자막 검사를 통과하지 못하면 그 문장만 기기에서 번역합니다.
- **12초 안에 응답이 없거나 CLI 실행에 실패하면 자동 번역이 꺼집니다.** 응답을 기다리던 문장부터 기기에서 번역합니다.

**기기 번역으로 전환** 또는 **재번역 끄기**를 누르면 연결은 유지하고 진행 중인 요청과 새 전송을 중단합니다. 이미 보낸 문장은 회수할 수 없습니다. 번역을 중지하면 전송 허용이 끝납니다. 저장 전 검토 화면에서는 다시 허용한 뒤 선택한 문장만 재번역할 수 있습니다.

[합성 자막 비교 결과](design/TRANSLATION_TRIAL.md)에서 기기 번역과 Claude Code·Codex의 응답 시간과 평가 범위를 확인할 수 있습니다. 일반 테스트는 외부 번역을 실행하지 않습니다. Mac에서 `test_controls.swift --wheel`은 별도 테스트 창에 휠 입력을 보내 메뉴의 스크롤을 확인합니다.

배포를 검토할 때는 [Claude Code의 인증 범위](https://code.claude.com/docs/en/legal-and-compliance)와 [OpenAI의 오픈소스 연동 방식](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)을 다시 확인하세요.

## Windows와 Ubuntu 빌드

두 운영체제에서 설치 파일을 만들기 전 실행 폴더만 빌드해 볼 수 있습니다. `--output`에 아직 없는 경로를 지정하세요. 생략하면 `dist/<버전>/<플랫폼>`을 사용합니다. `portable`과 `resources`의 `--llama` 옵션은 `CUETHREAD_LLAMA_SOURCE`보다 우선합니다.

```sh
cargo run --locked -p cue-native-build -- portable --output dist/local-test
cargo run --locked -p cue-native-build -- verify-portable --output dist/local-test
```

`portable`은 빌드한 폴더를 저장하기 전에 `verify-portable`을 실행합니다. 압축을 풀거나 설치한 사본에도 같은 명령을 써서 `CueThread.files.json`의 파일 목록과 SHA-256을 대조할 수 있습니다.

### Windows 11 x64

Rust의 MSVC x64 도구 모음, Visual Studio의 x64 C++ 빌드 도구와 재배포용 CRT·OpenMP 파일을 준비하세요. 창을 열려면 WebView2 Evergreen이 필요합니다. 설치 파일과 ZIP을 만들려면 Inno Setup 6과 `7z`도 필요합니다.

[패키징 스크립트](../support/package-windows.ps1)는 WebView2 설치 도구의 Microsoft 서명을 검사하고 `dist`에 `CueThread` 폴더와 설치형 EXE, 포터블 ZIP, 각 파일의 SHA-256을 만듭니다. 같은 이름의 출력이 있으면 중단합니다. PowerShell에서 다음 명령을 실행하세요.

```powershell
.\support\package-windows.ps1
cargo run --locked -p cue-native-build -- verify-portable --output dist/CueThread
(Start-Process .\dist\CueThread\CueThread.exe -ArgumentList '--check-window' -Wait -PassThru).ExitCode
```

`--check-window`는 모델을 설치하거나 오디오를 캡처하지 않고 실제 창을 연 뒤 준비 신호를 받으면 종료합니다. 성공하면 종료 코드는 0입니다. [설치·제거 검사](../support/test-windows-install.ps1)는 일회용 GitHub Actions 러너에서만 실행합니다.

### Ubuntu 24.04

x64와 arm64에서 빌드할 수 있습니다. Ubuntu에서는 [공통 준비](#공통-준비) 전에 다음 패키지를 설치하세요. `xvfb`, `xauth`, `dbus-x11`은 가상 화면에서 창을 검사할 때 사용합니다.

```sh
sudo apt-get update
sudo apt-get install -y build-essential cmake curl git pkg-config libwebkit2gtk-4.1-dev libpulse-dev imagemagick xvfb xauth dbus-x11
```

공통 준비가 끝나면 [DEB 패키징 스크립트](../support/package-linux.sh)를 실행하세요. `dist`에 현재 아키텍처용 DEB와 SHA-256 파일이 생깁니다. 다음은 x64 테스트 기기에 설치하고 검사하는 예입니다. arm64에서는 파일 이름의 `x64`를 `arm64`로 바꾸세요.

```sh
bash support/package-linux.sh
sudo apt-get install -y ./dist/CueThread-linux-x64.deb
cargo run --locked -p cue-native-build -- verify-portable --output /opt/CueThread
timeout 90s dbus-run-session -- xvfb-run -a cue-thread --check-window
```

## 패키지 검사 범위

`verify-macos`와 `verify-portable`은 [빈 임시 폴더에서 앱을 실행](../crates/native-build/src/smoke.rs)해 모델 목록, Qwen·Whisper 실행 경로와 번역 서버 버전을 확인합니다. macOS에서는 GPU 추론 없이 MLX-C 라이브러리 연결을 확인합니다. 음성 감지기는 번들에 있는 Silero VAD를 실제로 실행해 음성 샘플과 무음을 구별하는지 검사합니다.

인식·번역 가중치를 설치한 뒤에는 `--model-status`, `--check-local-translation`, `--replay-pcm support/sample.pcm`으로 확인하세요. `--activate-installed`는 사용 중인 구성을 바꾸므로 테스트할 때는 `CUETHREAD_MODEL_HOME`에 별도 절대 경로를 지정하세요. [모델 설치와 인식·번역 검사](../support/models.README.md)와 [화자 구분 검사](../support/speaker.README.md)를 참고하세요.

## GitHub Actions 빌드

| 시점 | 실행 내용 |
|---|---|
| `develop` 푸시 | 열린 PR이 없으면 실행하지 않습니다. |
| `main` 대상 PR 생성·수정 | [PR checks](../.github/workflows/checks.yml)에서 Rust 형식, JavaScript 문법, Clippy, 전체 워크스페이스와 기본 앱 테스트를 검사합니다. |
| `main` 병합·푸시 | [Desktop builds](../.github/workflows/build.yml)에서 macOS, Windows, Ubuntu 앱을 빌드하고 검사합니다. 문서, 릴리스 노트, 배포 도구 등 제외 목록의 파일만 바뀌면 실행하지 않습니다. |
| 소유자가 `vX.Y.Z` 태그를 푸시 | [Release tag](../.github/workflows/tag.yml)가 서명과 정식 릴리스를 요청합니다. 기존 빌드 파일을 사용합니다. |

### 정식 릴리스

[버전별 릴리스 노트](../.github/release-notes)에는 사용자가 체감할 변경 사항만 한국어로 작성합니다. 예를 들어 `v0.1.1`은 [v0.1.1.md](../.github/release-notes/v0.1.1.md)를 사용합니다. 다운로드 표와 가이드 링크는 공통 템플릿에서 자동으로 붙입니다. 해당 버전의 파일이 없거나 비어 있으면 서명 전에 중단합니다.

1. 릴리스 노트를 작성합니다. `Cargo.toml`과 `support/Info.plist`의 버전이 일치하는지 확인한 뒤 PR을 병합합니다. 병합 커밋 메시지에 `[skip ci]`를 넣으면 빌드가 생략됩니다.
2. 세 플랫폼 빌드가 모두 성공했는지 확인합니다. 문서만 바뀌었다면 이전 `main` 빌드를 재사용합니다. 아티팩트 보관 기간은 5일입니다. 만료됐으면 **Desktop builds → Run workflow**에서 `main`을 다시 빌드합니다.
3. 최신 `main` 커밋에 버전 태그를 만들어 푸시합니다. 예를 들어 버전이 0.1.1이면 태그는 `v0.1.1`입니다. 설치 파일 검토는 태그를 올리기 전에 마칩니다.

**GitHub에서 초안의 Publish release 버튼을 누르지 마세요.** 태그를 푸시하면 서명과 파일 첨부가 끝난 뒤 자동으로 공개됩니다. 먼저 공개하면 기존 릴리스를 보호하기 위해 서명 작업이 중단되고 소스 코드만 표시됩니다.

자동 서명은 저장소 소유자가 태그를 푸시해 **Release tag**가 성공한 경우에만 진행합니다. 다시 실행할 때도 소유자 계정을 사용하세요. 서명 전에 원래 워크플로의 경로와 실행 주체를 확인하고 태그와 최신 `main` 커밋, 앱 버전을 대조합니다. 최근 성공한 `main` 빌드가 이전 커밋이면 두 커밋 사이의 변경 파일을 검사합니다. 앱 소스, 의존성, 패키징 스크립트나 빌드 단계가 달라졌다면 서명하지 않습니다. `build.yml`만 수정해 빌드 단계를 바꾼 경우 **Desktop builds**를 수동으로 실행하세요.

macOS 앱과 DMG에 서명한 뒤 설치 파일 네 개와 `SHA256SUMS.txt`를 초안에 올립니다. GitHub의 파일 해시와 로컬 계산값을 대조하고 태그와 `main`이 그대로인지 확인한 뒤 공개합니다. [릴리스 본문](../.github/packaging/release.md)의 다운로드 링크에는 파일 해시 일부가 들어갑니다.

[다운로드 링크 검사](../.github/workflows/release-links.yml)는 공개된 릴리스의 첨부 파일 해시와 `SHA256SUMS.txt`를 대조한 뒤 링크를 갱신합니다. GitHub CLI를 사용할 수 있는 환경에서 `cargo run --locked -p cue-release-tools -- sync-links latest`로 최신 정식 릴리스의 링크를 검사할 수 있습니다. `--apply`를 생략하면 릴리스 본문을 변경하지 않습니다.

빌드가 끝나기 전에 태그를 올렸다면 같은 커밋의 빌드 성공 후 **Release tag**를 다시 실행합니다. 같은 태그의 공개 릴리스가 있으면 중단합니다. 초안은 대상이 `main`이고 제목과 본문이 템플릿에서 생성한 내용과 일치하며 첨부 파일이 없는 경우에만 이어서 사용합니다. 초안의 문서 링크에는 태그를 쓰고 게시할 때 빌드 커밋으로 고정합니다. 업로드가 실패하면 초안과 로그를 확인하고, 실패한 초안만 정리한 뒤 다시 실행하세요. 공개된 버전은 새 태그로 갱신합니다.

| 아티팩트 | 용도 |
|---|---|
| `CueThread-macos-arm64` | Apple Silicon 테스트용 임시 서명 앱 |
| `CueThread-linux-x64` | Ubuntu 24.04 x64 설치형 DEB |
| `CueThread-windows-x64` | Windows 설치형 EXE와 포터블 ZIP |
| `CueThread-macos-arm64-signed` | Developer ID로 서명한 앱이 담긴 서명된 DMG |

릴리스 파일을 검증하려면 같은 버전의 `SHA256SUMS.txt`를 받으세요. macOS 터미널에서 `shasum -a 256 CueThread-macos-arm64.dmg`를 실행하거나 Windows PowerShell에서 `Get-FileHash .\CueThread-windows-x64-Setup.exe`를 실행한 뒤 해당 파일의 값과 비교하세요. 포터블은 파일 이름을 `CueThread-windows-x64-Portable.zip`으로 바꾸세요.

### macOS 서명

로컬에서 [DMG 서명 스크립트](../support/sign-dmg.sh)를 사용할 때는 먼저 `cargo build --locked -p cue-release-tools`로 Finder 배치를 작성할 도구를 빌드하세요. 기본 실행 파일은 `target/debug/cue-release-tools`입니다. 다른 위치에 빌드했다면 `CUETHREAD_RELEASE_TOOL`에 실행 파일 경로를 지정하세요.

저장소 소유자가 Actions에서 **Sign macOS → Run workflow**를 열고 main을 선택합니다. 입력란에 main의 Desktop builds 실행 ID를 넣습니다. 실행 주소의 `/actions/runs/` 뒤에 표시되는 숫자입니다. [서명 작업](../.github/workflows/sign.yml)은 해당 실행의 세 플랫폼 빌드가 모두 성공했고 빌드에 사용한 파일이 현재 main과 동일한지 확인한 후 별도 러너에서 앱과 DMG를 차례로 서명합니다. DMG를 읽기 전용으로 열어 앱 서명과 응용 프로그램 폴더 링크를 검사합니다.

개발자 인증서와 개인 키를 포함하는 암호화된 PKCS#12의 Base64 값은 `macos-signing` 환경의 `MACOS_CERTIFICATE_P12`, 암호는 `MACOS_CERTIFICATE_PASSWORD` Secret으로 관리합니다. 환경에서는 main 브랜치만 허용합니다. 인증서 갱신 시 두 값을 함께 교체합니다. 서명 단계 종료 시 임시 키체인을 삭제합니다. 저장소가 공개되거나 협업자가 추가되면 환경 승인자와 main 보호 규칙을 재검토하세요.

이미 서명한 DMG가 릴리스 초안에 있으면 **Sign macOS → Run workflow**에서 빌드 실행 ID를 비우고 초안의 숫자 ID와 검토한 DMG의 SHA-256(64자리)을 입력합니다. 이 경로는 파일 해시를 대조한 후 공증과 검증만 수행합니다. 결과는 5일간 Actions에 보관하며 초안을 변경하거나 공개하지 않습니다.

빌드 실행 ID로 요청한 수동 서명은 공증과 릴리스 게시를 생략합니다. 태그로 자동 배포할 때는 서명한 DMG를 Apple에 제출합니다. `macos-signing` 환경에 App Store Connect 팀 API 키 파일(.p8)을 Base64로 인코딩한 값(`APPLE_API_KEY_P8`), 키 ID(`APPLE_API_KEY`), 발급자 ID(`APPLE_API_ISSUER`)를 각각 Secret으로 등록하세요. 키 파일을 저장소에 넣지 마세요.

Apple이 승인하면 DMG에 공증 티켓을 첨부하고 Gatekeeper로 DMG와 내부 앱을 확인합니다. 서명과 공증에 쓰는 임시 키체인과 키 파일을 정리한 뒤 서명한 앱을 실행해 검사합니다. 이 검사 전후로 DMG의 SHA-256이 달라지거나 공증 또는 검증에 실패하면 게시하지 않습니다.

로컬에서 기존 서명본을 공증할 때는 아래 명령으로 팀 API 키를 키체인에 한 번 등록합니다. 파일 경로, 키 ID, 발급자 ID를 본인 계정의 값으로 바꾸세요.

```sh
xcrun notarytool store-credentials CueThread --key "/path/to/AuthKey.p8" --key-id KEY_ID --issuer ISSUER_ID
```

Apple 계정으로 인증하려면 `xcrun notarytool store-credentials CueThread`를 실행하고 키 파일 경로에서 Enter를 누릅니다. 앱 전용 암호는 터미널의 입력 요청에만 입력합니다. 등록 후 서명된 DMG가 있는 경로를 지정해 공증합니다.

```sh
bash support/notarize-dmg.sh CueThread-macos-arm64.dmg
```

이미 티켓을 첨부한 파일은 같은 명령 끝에 `--verify`를 붙여 제출 없이 검증할 수 있습니다. 공증 후에는 DMG의 해시가 달라지므로 체크섬과 다운로드 링크를 함께 갱신하세요.

## 구현 참고 자료

[아키텍처와 코드 작성 기준](design/ARCHITECTURE.md) · [Rust 추론 구조와 실측 결과](design/RUST_INFERENCE.md) · [macOS 자막 처리 구조도](pipeline.html) · [실행 환경 패키징](../support/models.README.md)
