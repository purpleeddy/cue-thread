# CueThread 플랫폼 지원

[최신 릴리스](https://github.com/purpleeddy/cue-thread/releases/latest)에서 운영체제에 맞는 파일 하나를 받으세요. Windows와 Linux는 시험 단계입니다.

| 운영체제 | 파일 | 설치 및 실행 |
|---|---|---|
| macOS 26 이상 · Apple Silicon | DMG | 파일을 열고 CueThread를 응용 프로그램 폴더로 드래그하세요. 디스크를 추출한 뒤 응용 프로그램에서 실행하세요. |
| Windows 11 x64 | Setup.exe (권장) | 설치를 마치면 시작 메뉴에서 CueThread를 열 수 있습니다. 현재 사용자 계정에만 설치됩니다. |
| Windows 11 x64 | Portable.zip | 로컬 드라이브에 압축을 모두 풀고 `CueThread.exe`를 실행하세요. 같은 폴더의 DLL과 `resources`는 그대로 두세요. |
| Ubuntu 24.04 x64 | DEB | 다운로드한 폴더에서 `sudo apt install ./CueThread-linux-x64.deb`를 실행한 뒤 앱 목록에서 CueThread를 엽니다. |
| Ubuntu 24.04 ARM64 | 직접 빌드한 tar.gz | 압축을 푼 폴더에서 `./CueThread`를 실행하세요. |

처음 실행하면 **새 번역 → 추천 모델 설치**를 선택하세요. 다운로드 용량과 필요한 디스크 공간은 설치 전에 확인할 수 있습니다. 모델을 받을 때는 인터넷 연결이 필요합니다.

macOS 앱과 DMG는 Developer ID로 서명했으며 Apple 공증은 받지 않았습니다. Windows 앱과 설치 파일은 서명하지 않았습니다. 운영체제의 보안 설정에 따라 실행이 제한될 수 있습니다.

### Windows 실행 환경

기존 0.1.0 릴리스는 PC에 설치된 WebView2 Runtime, .NET Framework 4.8, Visual C++ x64 런타임을 사용합니다. 이 저장소에서 새로 빌드한 설치형과 포터블은 Python 3.12, .NET Desktop Runtime, Visual C++ 및 OpenMP 실행 파일을 함께 제공합니다. 음성 인식과 번역 모델은 처음 사용할 때 따로 받습니다.

Windows 11에 기본 제공되는 WebView2를 사용합니다. 설치되어 있지 않으면 실행할 때 설치 여부를 묻습니다. 동의하면 Microsoft 설치 도구가 인터넷에서 WebView2를 내려받습니다.

설치 파일이나 ZIP을 로컬 드라이브에 저장하세요. 포터블을 업데이트할 때는 이전 폴더에 덮어쓰지 말고 새 폴더에 압축을 푸세요.

설치형과 포터블은 같은 Windows 계정의 모델과 번역 기록을 공유합니다. 다른 PC로 포터블 폴더만 옮기면 모델과 기록은 따라가지 않습니다. 설치형은 **설정 → 앱 → 설치된 앱**에서 제거할 수 있습니다. 앱을 제거해도 모델과 기록은 남습니다.

### Ubuntu 실행 환경

Ubuntu 데스크톱에 필요한 시스템 패키지가 없으면 다음 명령으로 설치합니다. 일반 사용자로 실행하세요.

```sh
sudo apt install python3.12 python3-gi python3-gi-cairo gir1.2-gtk-3.0 gir1.2-webkit2-4.1 libpulse0 libgomp1 libsndfile1 xdg-utils pavucontrol fonts-noto-cjk
```

### 공통 단축키

Windows와 Linux에서는 Ctrl+Enter로 번역을 시작하거나 멈춥니다. Ctrl+1은 시스템 소리, Ctrl+2는 마이크를 전환합니다. 기본 출력 장치를 바꾼 후에는 해당 입력을 다시 켜세요. 출력 모니터를 찾지 못하면 캡처를 멈춥니다. 물리 마이크로 자동 전환하지 않습니다.

## Windows와 Linux 모델

| 구성 | 영어 인식 | 한국어 번역 | 첫 다운로드 |
|---|---|---|---:|
| 가볍게 | Qwen3-ASR 0.6B | Hy-MT3 1.8B Q4_K_M | 3.23 GB |
| 균형 있게 | Qwen3-ASR 0.6B | Hy-MT3 1.8B Q8_0 | 3.79 GB |
| 인식 강화 | Qwen3-ASR 1.7B | Hy-MT3 1.8B Q4_K_M | 6.05 GB |
| 정확도 우선 | Qwen3-ASR 1.7B | Hy-MT3 1.8B Q8_0 | 6.61 GB |
| 번역 강화 | Qwen3-ASR 1.7B | Hy-MT3 7B Q4_K_M | 9.85 GB |
| 최고 사양 | Qwen3-ASR 1.7B | Hy-MT3 7B Q8_0 | 13.43 GB |

추천 화면은 여섯 구성 중 네 개를 표시합니다. CPU 전용 환경에서는 7B 구성을 표시할 수 있어도 그 기기의 내장 음성 검사에서 지연이 없었던 경우에만 추천합니다. GPU 이름과 VRAM 여유는 CPU 추론 속도 추정에 사용하지 않습니다.

CPU용 Qwen 원본 가중치는 Transformers가 float32로 로드합니다. Mac용 MLX 8비트 파일과 용량 및 메모리 사용량이 다릅니다. 설치기는 CPU 파일을 별도 이름으로 보관합니다. 같은 플랫폼 안에서는 구성 간에 인식과 번역 파일을 공유합니다. 화자 구분에는 선택 설치하는 WeSpeaker ONNX 약 26.5 MB가 추가됩니다. 설치 화면의 여유 공간에는 미완료 파일과 64 MiB 예비 공간이 반영됩니다.

CPU 코어, 부하, 전체·가용 메모리와 디스크, 기존 설치 상태를 보고 초기 구성을 추정합니다. NVIDIA 도구가 표준 위치에 있으면 첫 GPU와 가용 VRAM을 참고용으로 표시합니다. 이 버전의 Windows와 Linux 패키지는 GPU 가속을 사용하지 않습니다. 대형 인식 모델은 충분한 메모리를 확보한 뒤 선택하세요. 실제 적합성은 설치 후 내장 음성 검사에서 확인합니다. CPU에서는 발화를 다시 인식하는 데 걸린 시간에 따라 중간 자막 갱신 간격을 1~4초로 조절합니다. 발화 종료 시 남은 음성을 처리합니다.

## 저장과 실행 구조

| 플랫폼 | 사용자 폴더 | 화면과 입력 |
|---|---|---|
| macOS | `~/Library/Application Support/CueThread` | AppKit, WKWebView, Core Audio, AVAudioEngine |
| Windows | `%LOCALAPPDATA%\CueThread` | WebView2, WASAPI 루프백과 기본 마이크 |
| Linux | `$XDG_DATA_HOME/CueThread` 또는 `~/.local/share/CueThread` | WebKitGTK, 기본 출력 모니터와 기본 마이크 |

기록은 `Library`, 모델은 `LocalModels`에 보관합니다. 실시간 인식용 음성은 입력별로 최근 60초까지 메모리에 둡니다. macOS에서 **이번 번역 녹음**이 켜져 있으면 별도로 압축한 음성을 기기에 보관합니다. 녹음과 다시 듣기는 현재 Mac에서 지원합니다. Rust와 데스크톱 호스트는 전용 파이프로 통신합니다. 번역 서버는 실행할 때마다 임의의 인증 키를 사용합니다.

macOS에서는 번역 서버가 사용자 전용 임시 폴더의 유닉스 소켓을 사용합니다. 음성 인식, 마이크 음성 감지, 화자 구분, 번역과 모델 검사 작업에는 `sandbox-exec`로 IP 통신을 차단합니다. 차단 정책을 적용할 수 없으면 해당 작업을 시작하지 않습니다. Windows와 Linux에서는 번역 서버가 `127.0.0.1`에만 연결하며 macOS의 운영체제 수준 차단은 적용되지 않습니다.

모델 설치나 이어받기를 요청하면 설치기가 HTTPS로 모델 파일을 받습니다. 다운로드 서버에는 연결 IP와 요청한 모델 파일, 이어받을 위치가 전달될 수 있습니다. 설치기에 음성, 자막, 용어집, 화자 특징이나 기기 분석 결과를 전달하지 않습니다.

- `src/desktop.rs`, `support/desktop.py`가 창, 권한 설정, 오디오, 휴지통을 연결합니다. Mac 어댑터는 `src/platform.rs`와 `native/`입니다.
- `src/catalog.rs`가 공통 카탈로그의 구성 순서와 번역·화자 모델을 유지하고 음성 인식 파일을 CPU용으로 교체합니다. 설치 시 파일별 SHA-256을 검사합니다. `src/job.rs`는 Windows 작업자와 하위 서버의 수명을 관리합니다.
- 자막 처리, 번역 검증, 화자 프로필, 세션 저장과 HTML·CSS·JS는 공유합니다. 운영체제별 데이터는 자동 동기화하지 않습니다.

## 개발 빌드

대상 OS에서 Rust 1.89 이상, Python 3.12, uv, Git, CMake와 C++ 빌드 도구를 준비합니다. Ubuntu에는 위의 시스템 패키지도 필요합니다. 아래 빌드는 패키지 의존성과 서버 소스만 준비합니다. 모델이나 사용자 데이터를 포함하지 않습니다.

```sh
git clone https://github.com/ggml-org/llama.cpp.git target/llama-portable
git -C target/llama-portable checkout 1579b02545274244eb159d204218d8dfab37baf0
python support/build_portable.py target/llama-portable --output dist/local-test
```

Windows는 Visual Studio의 x64 C++ 빌드 도구와 재배포용 CRT·OpenMP 파일이 필요합니다. `support/windows_runtime.py`에서 .NET 버전과 해시를 고정합니다. 패키지를 만들 때 WebView2 설치 도구의 Microsoft 서명을 확인합니다. 앱에 포함한 런타임은 자동으로 업데이트되지 않으므로 배포 전에 보안 업데이트를 확인하고 버전과 해시를 함께 갱신하세요. pywebview를 바꿀 때는 Windows 폴더 선택 대화상자 호환 코드도 확인하세요.

Windows 빌드에서 `CueThread.exe --check-window`는 모델을 설치하거나 오디오를 캡처하지 않고 실제 창을 연 뒤 화면에서 준비 신호를 받으면 종료합니다. PowerShell에서는 `(Start-Process .\CueThread.exe -ArgumentList '--check-window' -Wait -PassThru).ExitCode`로 결과를 확인합니다. 성공하면 0입니다.

Ubuntu에서는 `python3`을 사용합니다. 빌드 출력 폴더는 새 경로를 지정합니다. 실행 파일에 `--model-report`를 주면 기기와 모델 목록을 로컬에서 검사합니다. 설치 후 `--model-status`, `--check-local-translation`, `--replay-pcm support/sample.pcm`으로 확인할 수 있습니다. `--activate-installed`는 사용자 선택을 변경하므로 테스트할 때는 별도 절대 경로를 `CUETHREAD_MODEL_HOME`으로 지정합니다.


## 용어와 음성 처리

작은 시스템 소리 감지와 잡음 확인은 Rust 공통 경로에 있다. 영어 인식용 용어는 macOS의 MLX 스트리밍에만 적용하고, Windows와 Linux는 한국어 표기가 있는 용어를 번역에서만 참고한다. 휴대용 실행 환경에서 지원하지 않는 인식 설정은 숨긴다. 수치 비교와 실제 앱 검증은 Apple Silicon Mac에서 했다.

## GitHub Actions 빌드

| 시점 | 실행 내용 |
|---|---|
| `develop` 푸시 | 열린 PR이 없으면 실행하지 않습니다. |
| `main` 대상 PR 생성·수정 | [PR checks](../.github/workflows/checks.yml)에서 Rust 형식, JavaScript 문법, Python 단위 테스트를 검사합니다. |
| `main` 병합·푸시 | [Desktop builds](../.github/workflows/build.yml)에서 macOS, Windows, Ubuntu 앱을 빌드하고 검사합니다. |
| 소유자가 `vX.Y.Z` 태그를 푸시 | [Release tag](../.github/workflows/tag.yml)가 서명과 정식 릴리스를 요청합니다. 기존 빌드 파일을 사용합니다. |

### 정식 릴리스

1. `Cargo.toml`과 `support/Info.plist`의 버전을 맞추고 PR을 병합합니다. 병합 커밋 메시지에 `[skip ci]`를 넣으면 빌드가 생략됩니다.
2. 최신 `main` 커밋의 세 빌드가 모두 성공했는지 확인합니다. 아티팩트 보관 기간은 5일입니다. 만료됐으면 **Desktop builds → Run workflow**에서 `main`을 다시 빌드합니다.
3. 같은 커밋에 버전 태그를 만들어 푸시합니다. 예를 들어 버전이 0.1.1이면 태그는 `v0.1.1`입니다. 태그를 올리면 자동으로 배포되므로 설치 파일 검토를 먼저 마칩니다.

기본 브랜치의 서명 작업이 태그, 버전, 빌드 커밋을 대조합니다. macOS 앱과 DMG에 서명한 뒤 설치 파일 네 개와 `SHA256SUMS.txt`를 초안에 올립니다. GitHub의 파일 해시와 로컬 계산값을 대조하고 태그와 `main`이 그대로인지 확인한 뒤 공개합니다. [릴리스 본문](../.github/packaging/release.md)의 다운로드 링크에는 파일 해시 일부가 들어갑니다.

빌드가 끝나기 전에 태그를 올렸다면 같은 커밋의 빌드 성공 후 **Release tag**를 다시 실행합니다. 같은 태그의 초안이나 공개 릴리스가 있으면 작업을 중단합니다. 업로드가 실패하면 초안과 로그를 확인하고, 실패한 초안만 정리한 뒤 다시 실행하세요. 공개된 버전은 새 태그로 갱신합니다.

| 아티팩트 | 용도 |
|---|---|
| `CueThread-macos-arm64` | Apple Silicon 테스트용 임시 서명 앱 |
| `CueThread-linux-x64` | Ubuntu 24.04 x64 설치형 DEB |
| `CueThread-windows-x64` | Windows 설치형 EXE와 포터블 ZIP |
| `CueThread-macos-arm64-signed` | Developer ID로 서명한 앱이 담긴 서명된 DMG |

릴리스 파일을 검증하려면 같은 버전의 `SHA256SUMS.txt`를 받으세요. macOS 터미널에서 `shasum -a 256 CueThread-macos-arm64.dmg`를 실행하거나 Windows PowerShell에서 `Get-FileHash .\CueThread-windows-x64-Setup.exe`를 실행한 뒤 해당 파일의 값과 비교하세요. 포터블은 파일 이름을 `CueThread-windows-x64-Portable.zip`으로 바꾸세요.

### macOS 서명

저장소 소유자가 Actions에서 **Sign macOS → Run workflow**를 열고 main을 선택합니다. 입력란에 main의 Desktop builds 실행 ID를 넣습니다. 실행 주소의 `/actions/runs/` 뒤에 표시되는 숫자입니다. [서명 작업](../.github/workflows/sign.yml)은 해당 실행의 세 플랫폼 빌드가 모두 성공했고 커밋이 현재 main과 동일한지 확인한 후 별도 러너에서 앱과 DMG를 차례로 서명합니다. DMG를 읽기 전용으로 열어 앱 서명과 응용 프로그램 폴더 링크를 검사합니다.

개발자 인증서와 개인 키를 포함하는 암호화된 PKCS#12의 Base64 값은 `macos-signing` 환경의 `MACOS_CERTIFICATE_P12`, 암호는 `MACOS_CERTIFICATE_PASSWORD` Secret으로 관리합니다. 환경에서는 main 브랜치만 허용합니다. 인증서 갱신 시 두 값을 함께 교체합니다. 서명 단계 종료 시 임시 키체인을 삭제합니다. 저장소가 공개되거나 협업자가 추가되면 환경 승인자와 main 보호 규칙을 재검토하세요.

서명만으로 Apple 공증이 완료되지는 않습니다. 수동 서명은 GitHub Releases에 게시하지 않습니다. 자동 배포와 수동 서명 모두 Apple 공증은 제출하지 않습니다.
