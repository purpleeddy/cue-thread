# CueThread Chrome 개발판

Chrome 142 이상에서 압축을 푼 폴더를 `chrome://extensions`의 개발자 모드로 불러옵니다. `manifest.json`이 있는 폴더를 선택하세요. 번역할 탭에서 CueThread 아이콘을 누르고 번역 언어를 고른 뒤 시작합니다. 탭이 이동하면 번역이 중단됩니다. 패널과 오버레이를 모두 닫기 전에 필요한 내용은 내보내세요.

| 사용 방식 | 처리 위치 | 필요한 항목 |
| --- | --- | --- |
| 확장만 사용 | Chrome에서 Whisper로 음성을 인식하고 Chrome 내장 번역기로 번역 | Chrome 번역 언어 팩과 음성 인식 모델 1개 |
| 앱에서 탭 번역 | Chrome이 탭 소리를 연결된 Mac 앱으로 보내고 앱이 원문과 번역을 반환 | 연동용 앱과 설치된 로컬 모델 |
| Chrome에서 번역하고 앱에 표시 | Chrome에서 처리한 원문과 번역만 앱에 전달 | 연결된 앱 |
| 앱 세션 보기 | 공유를 켠 뒤 시작한 발화의 원문과 번역을 Chrome에 표시 | 앱에서 공유 후 90초 내 연결 |

처음 모델을 받을 때 인터넷 연결이 필요합니다. Chrome 내장 번역기가 지원되지 않으면 확장 단독 번역을 시작할 수 없습니다.

## 앱의 모델로 번역하기

1. Mac의 연동용 앱에서 음성 인식 모델과 번역 모델을 설치하고 사용할 구성을 선택합니다.
2. [앱을 등록](chrome-host.md)한 뒤 확장 패널에서 **설정 → 데스크톱 앱 → 연결**을 누릅니다.
3. **앱에서 번역**을 켜고 번역할 탭에서 시작합니다. 상단의 모델 선택기에 **앱**이 표시됩니다. 모델을 바꾸려면 번역을 중지하고 앱에서 구성을 변경한 뒤 다시 시작합니다.

Chrome은 탭 소리를 보내고, Mac 앱은 이미 설치된 모델로 음성을 인식하고 번역합니다. Chrome용 Whisper나 번역 언어 팩은 필요하지 않습니다. 화자 구분은 앱에 설치된 화자 모델을 사용합니다. 화자 모델이 없어도 번역할 수 있습니다.

앱에서 탭을 번역하면 별도 프로세스가 모델 파일을 엽니다. 앱과 확장에서 각각 번역을 시작하면 메모리 사용량이 늘어날 수 있습니다. 같은 번역을 두 화면에서 보려면 앱에서 **Chrome에 공유**를 켜고 확장 설정에서 **앱 세션 보기**를 선택하세요.

**앱에서 번역**을 끄면 Chrome이 자체 모델로 처리합니다. 이때 연동 창을 닫아도 탭 번역은 계속됩니다. Windows와 Linux에서는 Chrome에서 번역한 결과를 앱에 표시하거나 앱의 번역을 공유할 수 있습니다.

## Chrome에서 번역

패널 상단에서 번역 언어와 음성 인식 모델을 선택합니다. 처음에는 표시 언어에 맞춰 번역합니다. 번역 언어를 직접 고르면 다음에도 그 선택을 유지합니다. 번역을 시작하면 상단에 실제로 사용하는 모델이 표시됩니다.

하단의 **원문**을 켜면 번역문 아래에 원문이 보입니다. **탭 자막**을 켜면 보고 있는 탭 위에도 번역이 표시됩니다. 표시 언어, 테마와 화자 구분은 오른쪽 위 설정에서 바꿀 수 있습니다.

| 설정 | 모델 | 첫 다운로드 |
| --- | --- | --- |
| 자동 | 하드웨어 가속이 가능한 WebGPU와 논리 프로세서 6개 이상, 메모리 8GB 이상이면 Small을 우선 사용합니다. 그 외에는 Base를 사용합니다. | 선택된 모델 1개 |
| 속도 우선 | Whisper Base Q5_1 | 약 60MB |
| 정확도 우선 | Whisper Small Q8_0 | 약 264MB |

Chrome이 제공하는 사양은 근삿값입니다. 메모리를 보고하지 않는 브라우저에서는 GPU와 프로세서만 확인합니다. 자동 모드에서 Small을 받을 수 없을 때는 이전에 받아 둔 Base를 사용합니다. 모델은 다시 시작해도 재사용하며 **음성 인식 모델 삭제**로 지울 수 있습니다. Chrome이 관리하는 번역 언어 팩은 유지됩니다.

**화자 구분**을 켜면 확장에 포함된 WeSpeaker가 음성을 분석해 별명을 붙입니다. 짧은 대답이나 여러 사람이 겹쳐 말하는 구간에는 이름이 안 붙을 수 있습니다. 분석이 늦어져도 번역은 계속합니다. 음성 특징은 이번 번역에서만 사용합니다. 화면에 표시된 별명은 내보낸 텍스트에 포함되며, 앱에 표시할 때는 번역과 함께 앱으로 전달될 수 있습니다.

번역이 바뀌면 달라진 부분을 잠시 색과 밑줄로 표시합니다. 숫자를 더 들어야 하는 경우 앞부분을 먼저 보여줍니다. 마지막 번역에서 금액이나 부정 표현 등이 원문과 맞지 않으면 **원문 확인**을 표시합니다. 잘못 인식된 숫자나 한 문장 안에 섞인 두 언어까지 항상 바로잡을 수 있는 것은 아닙니다.

탭 위에 자막을 표시하려면 스크립트 실행 권한이 필요합니다. 브라우저 기본 동영상 전체 화면이나 다른 도메인의 iframe 전체 화면에서는 패널을 이용하세요. 예시 대화로 화면만 확인하려면 `sh support/build-chrome.sh --panel-only`를 실행한 뒤 [패널 미리보기](../extension/panel/index.html)를 여세요. 이때는 탭의 소리를 사용하지 않습니다.

## 빌드와 테스트

Rust의 wasm32-unknown-unknown 타깃, Node.js 22.18 이상, curl, shasum, tar, zip을 사용합니다.

배포용 확장을 처음 빌드할 때는 CMake, Git, make와 Emscripten을 준비하세요. Emscripten 4.0.14에서 검증했습니다. `emcmake`가 경로에 있으면 고정된 Whisper 소스에 [첫 구간 재사용 패치](../extension/asr/reuse-encoder.patch)를 적용해 컴파일합니다. 언어를 자동 감지하면서 계산한 음성 특징은 같은 호출의 첫 구간이 같은 위치에서 시작할 때만 재사용합니다.

다음 빌드부터는 `target/chrome-runtime`에 저장된 결과를 사용합니다. 저장된 결과와 `emcmake`가 모두 없으면 빌드 로그에 `Using stock Whisper WASM`을 표시하고 기존 패키지로 빌드합니다. 이 경우 첫 구간을 두 번 계산합니다. 확장 사용자에게는 빌드 도구가 필요하지 않습니다.

```sh
rustup target add wasm32-unknown-unknown
sh support/build-chrome.sh
cargo test --locked --workspace --all-features
python3 tests/test_chrome_host.py
python3 tests/test_chrome_score.py
node --test tests/chrome/host.test.mjs
```

빌드하면 `dist/CueThread-Chrome.zip`과 개발용 `extension/` 폴더가 준비됩니다. 앱 번들에는 확장 ZIP이나 브라우저용 모델이 포함되지 않습니다. 음성 구간 판정, 문장 결합, 반복 감지, 숫자 처리, [회의 표현 해석](../src/models/hy/source.rs), 번역 검증과 화자 구분은 앱과 같은 Rust 소스로 빌드합니다. [시작 화면](../ui/welcome.js), [공통 컨트롤](../ui/controls.css), [화자 표시와 번역 보정](../ui/caption-render.js), [디자인 토큰](../ui/tokens.css)은 `ui/`에서 수정합니다. 공통 코드를 수정한 뒤에는 확장도 다시 빌드하고 Chrome에서 새로고침하세요. 각 플랫폼에서 입력 처리, 모델 호출, 조작 방식과 권한을 관리합니다.

Playwright를 설치한 환경에서 아래 명령으로 별도 프로필을 사용해 검증할 수 있습니다. 패널 검사는 Chrome for Testing에서 실제 사이드 패널을 엽니다. 번역과 음성 재생 검사는 Google Chrome과 번역 언어 팩이 필요합니다. 앱 연동 검사는 Chrome for Testing의 임시 프로필에만 호스트를 등록합니다. 마지막 종료 검사는 Mac에서 모델과 탭 소리 없이 실행합니다.

```sh
node tests/chrome/panel.cjs
node tests/chrome/overlay.cjs
node tests/chrome/speakers.cjs
node tests/chrome/translation.cjs .local/chrome-qa
SPEAKERS=1 node tests/chrome/replay.cjs .local/chrome-qa /path/to/ggml-base-q5_1.bin ko
ASR_CPU=1 SPEAKERS=1 node tests/chrome/replay.cjs .local/chrome-qa /path/to/ggml-base-q5_1.bin ko
SPEAKERS=1 node tests/chrome/replay.cjs .local/chrome-qa /path/to/ggml-small-q8_0.bin en /path/to/korean-16k-mono-s16le.pcm
node tests/chrome/native.cjs --standalone .local/chrome-qa
node tests/chrome/native.cjs dist/CueThread-Chrome.app/Contents/MacOS/CueThread
SPEAKERS=0 node tests/chrome/native.cjs dist/CueThread-Chrome.app/Contents/MacOS/CueThread
xcrun swift tests/chrome/lifecycle.swift dist/CueThread-Chrome.app/Contents/MacOS/CueThread "$(python3 support/chrome-host.py origin)"
```

`SPEAKERS=0`은 테스트 프로필에서 화자 모델이 없는 상태를 재현합니다. 기존 모델 파일을 지우지 않습니다. 번역 결과가 나오고 시간 초과 경고 없이 끝나야 합니다.

음성 재생 테스트는 로컬 웹 페이지에서 확장의 처리 코드를 불러옵니다. `native.cjs`는 별도 프로필에서 실제 탭 소리를 캡처합니다. `--standalone`은 테스트용 Chrome 프로필의 번역 구성 요소를 복사해 확장 단독 실행과 오프라인 재시작을 검사합니다. 테스트 프로필을 개인용 프로필과 분리하세요.

`ASR_CPU=1`은 테스트용 Chrome에서 그래픽 가속을 끄고 WebGPU 없이 음성을 인식합니다. 같은 모델과 화자 설정으로 비교하세요. `replay.cjs`는 같은 방향으로 재생할 때마다 결과를 덮어씁니다. 비교할 결과는 다음 실행 전에 별도 폴더로 복사하세요.

음성 인식만 비교할 때는 녹음마다 정답이 있는 `clips.json`을 사용합니다. JSON 배열의 각 항목에는 고유한 `id`, 언어 `lang`(`en` 또는 `ko`), 정답 `ref`, 16kHz 모노 16비트 리틀 엔디언 PCM 파일 경로 `pcm`, 파일의 SHA-256 값 `sha`가 필요합니다. 상대 경로는 목록 파일을 기준으로 합니다. 모델에는 음성만 전달합니다. 아래 결과에는 영어 단어 오류율, 한국어 문자 오류율, 음성 전체를 한 번에 인식하는 데 걸린 시간이 나옵니다. 실시간 첫 번역 시간은 아래 회의 재생 검사에서 확인하세요.

```sh
node tests/chrome/replay.cjs .local/chrome-qa /path/to/ggml-base-q5_1.bin --clips clips.json
node tests/chrome/replay.cjs .local/chrome-qa /path/to/ggml-small-q8_0.bin --clips clips.json
python3 tests/chrome/score.py clips clips.json .local/chrome-qa/clips-{base,small}.json
```

[회의 검증 자료](../evaluation/meeting/README.md)를 준비해 앱과 같은 구간을 1배속으로 재생할 수 있습니다. 아래 명령은 음원 해시를 대조하고 구간별로 새 세션을 시작합니다. 실행마다 새 결과 폴더를 지정하세요. 한국어 IT 검사는 미리 정한 용어를 원문과 번역문에서 각각 확인합니다. 영어 회의 검사는 자동 자막과의 단어 차이를 측정합니다. 두 수치 모두 전체 번역의 정확도를 나타내지는 않습니다.

```sh
SPEAKERS=1 python3 tests/chrome/meeting.py korean_it /path/to/it .local/chrome-qa /path/to/ggml-small-q8_0.bin .local/chrome-it
SPEAKERS=1 python3 tests/chrome/meeting.py fresh10 /path/to/fresh10 .local/chrome-qa /path/to/ggml-small-q8_0.bin .local/chrome-fresh
```

영어 회의 중 따로 남겨 둔 3개 구간은 마지막 명령에 `--split holdout`을 붙여 다른 폴더에 저장합니다. 속도는 번역이 확정된 행에서 측정합니다. 행이 나뉘거나 합쳐질 수 있어 전체 행 수와 번역이 나온 행 수도 함께 확인하세요.

| 항목 | 측정 기준 |
| --- | --- |
| `row_first_ms` | 행 시작부터 첫 번역까지 걸린 시간. 주제만 보인 경우도 포함합니다. |
| `row_beyond_topic_ms` | 행 시작부터 첫 번역까지 걸린 시간. 원문이 말줄임표로 끝나는 미리보기만 제외하고, 확정된 행은 포함합니다. |
| `row_stable_lead_ms` | 행 시작부터 번역 첫 부분이 마지막까지 유지되기 시작한 시점까지 걸린 시간. 한국어는 글자 4개, 영어는 단어 2개를 비교합니다. |
| `row_final_ms` | 행의 음성 구간이 끝난 뒤 번역이 확정될 때까지 걸린 시간. 나중에 화자 이름이 붙어도 달라지지 않습니다. |
| `erased_per_100_chars` | 최종 번역 100자당 읽는 도중 사라지거나 교체된 글자 수. 문장 뒤에 글자가 추가되기만 하면 0입니다. |

이 시간은 처리 결과가 나오는 시점을 기준으로 하며 화면에 그리는 시간과 모델 준비 시간은 제외합니다. 문구가 일찍 안정돼도 뜻이 정확하다는 보장은 없습니다.

글자 수는 공백과 문장부호, 대소문자 차이를 제외하고 셉니다. 앞뒤 번역에서 순서가 유지된 글자를 최대한 짝지은 뒤 이전 번역에서 사라진 글자를 집계합니다. 잠시 번역을 기다리며 이전 문장이 계속 보이면 세지 않습니다. 취소된 행과 반복 수정도 포함하므로 100을 넘을 수 있습니다. 음악만 담은 구간은 따로 검사합니다.
