# CueThread 플랫폼 지원

Windows와 Linux 패키지는 시험판입니다. 모델은 설치 버튼을 누른 뒤에만 내려받습니다. 실행 파일과 같은 폴더에 있는 `resources`를 함께 유지하세요.

| 대상 | 실행 | 준비 사항 |
|---|---|---|
| macOS 26 이상, Apple Silicon | CueThread.app | 기존 MLX·Metal 경로와 사용자 폴더를 사용합니다. |
| Windows 11 x64 | ZIP을 로컬 폴더에 풀고 CueThread.exe 실행 | WebView2 Runtime, .NET Framework 4.8, Visual C++ x64 런타임이 필요합니다. Python 3.12가 포함됩니다. |
| Ubuntu 24.04 x64 또는 ARM64 | tar.gz를 풀고 폴더 안에서 `./CueThread` 실행 | 배포판의 Python 3.12와 GTK 3, WebKitGTK 4.1, PulseAudio 또는 PipeWire의 PulseAudio 호환 서버를 사용합니다. |

Ubuntu 데스크톱에 필요한 시스템 패키지가 없으면 다음 명령으로 설치합니다. 일반 사용자로 실행하세요.

```sh
sudo apt install python3.12 python3-gi python3-gi-cairo gir1.2-gtk-3.0 gir1.2-webkit2-4.1 libpulse0 libgomp1 libsndfile1 xdg-utils pavucontrol fonts-noto-cjk
```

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

기록은 `Library`, 모델은 `LocalModels`에 보관합니다. 음성은 입력별로 최근 60초까지 메모리에 둡니다. Rust와 데스크톱 호스트는 전용 파이프로 통신합니다. 번역 서버는 임의 키를 생성해 127.0.0.1에만 연결합니다. 모델 작업자는 외부 연결을 차단하고 설치기만 명시적인 설치 요청에서 HTTPS를 사용합니다.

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

Ubuntu에서는 `python3`을 사용합니다. 빌드 출력 폴더는 새 경로를 지정합니다. 실행 파일에 `--model-report`를 주면 기기와 모델 목록을 로컬에서 검사합니다. 설치 후 `--model-status`, `--check-local-translation`, `--replay-pcm support/sample.pcm`으로 확인할 수 있습니다. `--activate-installed`는 사용자 선택을 변경하므로 테스트할 때는 별도 절대 경로를 `CUETHREAD_MODEL_HOME`으로 지정합니다.


## 용어와 음성 처리

작은 시스템 소리 감지와 잡음 확인은 Rust 공통 경로에 있다. 영어 인식용 용어는 macOS의 MLX 스트리밍에만 적용하고, Windows와 Linux는 한국어 표기가 있는 용어를 번역에서만 참고한다. 휴대용 실행 환경에서 지원하지 않는 인식 설정은 숨긴다. 수치 비교와 실제 앱 검증은 Apple Silicon Mac에서 했다.

## GitHub Actions 빌드

[Desktop builds](../.github/workflows/build.yml)는 main에 푸시하거나 버전 태그를 만들 때, main 대상 PR과 수동 실행에서 두 운영체제를 각각 검사하고 빌드합니다. PR에서는 패키지를 올리지 않습니다. 다른 실행에서는 Actions 결과의 아티팩트를 내려받아 압축을 풀면 배포 ZIP과 SHA-256 파일이 나옵니다. 보관 기간은 5일입니다. 모델 가중치, 개인 녹음과 사용자 설정은 패키지에 넣지 않습니다.

| 아티팩트 | 용도 |
|---|---|
| `CueThread-macos-arm64` | Apple Silicon 테스트용 임시 서명 앱 |
| `CueThread-windows-x64` | Windows x64용 서명 없는 실행 파일과 런타임 |
| `CueThread-macos-arm64-signed` | 별도 서명 작업에서 만든 Developer ID 서명 앱 |

macOS 배포 ZIP은 압축을 푼 폴더에서 `shasum -a 256 -c CueThread-macos-arm64-signed.zip.sha256`으로 확인합니다. Windows에서는 PowerShell의 `Get-FileHash .\CueThread-windows-x64.zip` 결과를 같은 폴더의 SHA-256 파일과 비교합니다.

### macOS 서명

저장소 소유자가 Actions에서 **Sign macOS → Run workflow**를 열고 main을 선택합니다. 입력란에 main의 Desktop builds 실행 ID를 넣습니다. 실행 주소의 `/actions/runs/` 뒤에 표시되는 숫자입니다. [서명 작업](../.github/workflows/sign.yml)은 해당 실행의 macOS 작업이 성공했고 앱 소스가 현재 main과 동일한지 확인한 후 별도 러너에서 ZIP을 다시 서명합니다.

개발자 인증서와 개인 키를 포함하는 암호화된 PKCS#12의 Base64 값은 `macos-signing` 환경의 `MACOS_CERTIFICATE_P12`, 암호는 `MACOS_CERTIFICATE_PASSWORD` Secret으로 관리합니다. 환경에서는 main 브랜치만 허용합니다. 인증서 갱신 시 두 값을 함께 교체합니다. 서명 단계 종료 시 임시 키체인을 삭제합니다. 저장소가 공개되거나 협업자가 추가되면 환경 승인자와 main 보호 규칙을 재검토하세요.

서명만으로 Apple 공증이 완료되지는 않습니다. 이 워크플로는 공증 제출과 GitHub Releases 게시를 수행하지 않습니다.
