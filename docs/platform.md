# CueThread 설치 및 플랫폼별 지원 범위

[최신 릴리스](https://github.com/purpleeddy/cue-thread/releases/latest)에서 운영체제에 맞는 파일 **하나**를 받으세요. 모델은 설치 파일에 포함되지 않습니다. 앱에서 처음 번역을 시작할 때 별도로 받습니다.

| 사용 환경 | 받을 파일 | 지원 단계 |
|---|---|---|
| macOS 26 이상 · Apple Silicon | `CueThread-macos-arm64.dmg` | 정식 |
| Windows 11 x64 | `CueThread-windows-x64-Setup.exe` 또는 `CueThread-windows-x64-Portable.zip` | 시험판 |
| Ubuntu 24.04 x64 | `CueThread-linux-x64.deb` | 시험판 |

Intel Mac, Windows ARM64, Ubuntu ARM64용 설치 파일은 제공하지 않습니다.

## 설치 방법

### macOS

1. DMG를 열고 **CueThread**를 **Applications** 폴더로 드래그합니다.
2. Finder에서 CueThread 디스크를 추출한 뒤 **응용 프로그램** 폴더에서 앱을 엽니다.
3. **새 번역**에서 모델을 설치합니다. Python이나 Xcode를 따로 설치할 필요가 없습니다.

Mac의 칩과 운영체제 버전은 **Apple 메뉴 → 이 Mac에 관하여**에서 확인하세요.

### Windows

시작 메뉴에서 실행하려면 **설치형**을 받으세요. 폴더에 압축을 풀고 바로 쓰려면 **포터블**을 받으세요.

- **설치형** — `Setup.exe`로 끝나는 파일을 실행합니다. 현재 사용자 계정에 설치됩니다. 제거할 때는 Windows **설정 → 앱 → 설치된 앱**에서 CueThread를 찾으세요.
- **포터블** — ZIP 전체를 로컬 드라이브에 풀고 폴더 안의 `CueThread.exe`를 실행합니다. 옆에 있는 DLL과 `resources` 폴더도 필요합니다. 업데이트할 때는 새 폴더에 압축을 푸세요.

두 버전은 같은 Windows 계정의 모델과 기록을 공유합니다. 포터블 폴더만 다른 PC로 복사하면 모델과 기록은 따라가지 않습니다. 설치형 앱을 제거해도 모델과 기록은 남습니다.

0.1.1부터 Python, .NET Desktop Runtime, Visual C++ 및 OpenMP 실행에 필요한 파일을 함께 제공합니다. **WebView2 Runtime**은 Windows에 설치된 버전을 씁니다. 없으면 앱이 설치 여부를 묻습니다. 동의하면 Microsoft 설치 도구가 인터넷에서 내려받습니다.

### Ubuntu

DEB 파일을 받은 폴더에서 터미널을 열고 다음 명령을 실행하세요. 필요한 시스템 패키지도 함께 설치합니다.

```sh
sudo apt install ./CueThread-linux-x64.deb
```

설치 후 앱 목록에서 **CueThread**를 열거나 터미널에서 `cue-thread`를 실행하세요. 앱은 일반 사용자 계정으로 실행합니다.

## 운영체제별 기능

| 기능 | macOS | Windows 11 · Ubuntu 24.04 |
|---|---|---|
| 시스템 소리와 마이크 입력 | 지원 | 지원 |
| 영어 원문과 한국어 자막 표시 | 지원 | 지원 |
| 영어·한국어 자동 인식 | 지원 | 영어 고정 |
| 음성 인식 모델 | Qwen3-ASR 4비트·8비트, Whisper Small·Large v3 Turbo | CPU용 Qwen3-ASR, Whisper Small·Large v3 Turbo |
| 번역 모델 | Hy-MT3 1.8B·7B | Hy-MT3 1.8B·7B |
| 등록한 용어 활용 | 번역, Qwen3-ASR 영어 인식 | 번역 |
| 화자 구분 | 별도 설치 | 별도 설치 |
| 자막 저장과 제목 검색 | 지원 | 지원 |
| 녹음과 문장별 다시 듣기 | 지원 | 미지원 |

Windows와 Ubuntu 배포판은 CPU로 음성을 인식하고 번역합니다. 기기 분석에 그래픽 카드 정보가 표시돼도 GPU 가속을 사용하지 않습니다. 같은 모델도 기기 부하와 발화 속도에 따라 자막이 늦게 나올 수 있습니다.

## 모델을 처음 받을 때

앱에서 **새 번역 → 추천 모델 설치**를 선택하세요. 아래 표는 기존 파일이 하나도 없을 때의 다운로드 용량입니다. 앱에는 기기에 맞춰 고른 구성이 표시됩니다.

| 구성 | Qwen3-ASR | Hy-MT3 | Mac | Windows·Ubuntu |
|---|---|---|---:|---:|
| 가볍게 | 0.6B | 1.8B Q4 | 2.36 GB | 3.23 GB |
| 균형 있게 | 0.6B | 1.8B Q8 | 2.92 GB | 3.79 GB |
| 인식 강화 | 1.7B | 1.8B Q4 | 3.82 GB | 6.05 GB |
| 정확도 우선 | 1.7B | 1.8B Q8 | 4.38 GB | 6.61 GB |
| 번역 강화 | 1.7B | 7B Q4 | 7.61 GB | 9.85 GB |
| 최고 사양 | 1.7B | 7B Q8 | 11.19 GB | 13.43 GB |

Mac은 8비트 인식 모델, Windows와 Ubuntu는 CPU용 모델을 기준으로 계산했습니다. 앱에 표시되는 **필요한 여유 공간**에는 설치용 예비 공간이 포함됩니다.

**직접 선택**에서 Whisper를 고르면 호환되는 번역 모델을 함께 사용할 수 있습니다. 같은 번역 모델이 이미 있다면 음성 인식 파일만 받습니다. Whisper Small은 약 190 MB, Large v3 Turbo는 약 874 MB입니다. 화자 구분 모델은 별도로 약 26.5 MB를 받습니다.

## 저장 위치와 인터넷 연결

| 운영체제 | 기본 데이터 폴더 |
|---|---|
| macOS | `~/Library/Application Support/CueThread` |
| Windows | `%LOCALAPPDATA%\CueThread` |
| Ubuntu | `$XDG_DATA_HOME/CueThread` 또는 `~/.local/share/CueThread` |

번역 기록은 기본 데이터 폴더의 `Library`에, 모델은 `LocalModels`에 저장합니다. 이전 버전에서 설치한 화자 구분 모델은 `SpeakerModels`에 있을 수 있습니다. 모델 위치를 변경했다면 **모델 → 설치됨 → 모델 폴더 보기**로 확인하세요.

음성 인식과 번역은 기기에서 처리합니다. 모델 설치가 끝나면 인터넷 없이 번역할 수 있습니다. 모델을 받거나 이어받을 때 다운로드 서버는 연결 IP, 요청한 파일과 이어받을 위치를 볼 수 있습니다. 음성, 자막, 용어집과 기기 분석 결과는 보내지 않습니다.

macOS에서는 앱과 번역 서버가 기기 안의 전용 소켓으로 통신합니다. Windows와 Ubuntu에서는 같은 컴퓨터에서만 접근할 수 있는 `127.0.0.1`을 사용합니다. macOS에서 추론 작업에 적용하는 별도의 인터넷 통신 차단 정책은 Windows와 Ubuntu에는 적용되지 않습니다.

## 설치 파일 확인

macOS 앱과 DMG는 Developer ID로 서명했으며 Apple 공증은 받지 않았습니다. Windows와 Ubuntu 배포 파일에는 코드 서명이 없습니다. 운영체제나 조직의 보안 정책에 따라 실행이 제한될 수 있습니다.

파일이 온전히 내려받아졌는지 확인하려면 같은 릴리스의 `SHA256SUMS.txt`를 받으세요. 다운로드 폴더에서 아래 명령을 실행한 뒤 같은 파일 이름 옆의 해시와 비교합니다. 값이 다르면 해당 파일을 실행하지 말고 다시 받으세요.

| 환경 | 명령 |
|---|---|
| macOS 터미널 | `shasum -a 256 CueThread-macos-arm64.dmg` |
| Windows PowerShell | `Get-FileHash .\CueThread-windows-x64-Setup.exe` |
| Windows 포터블 | `Get-FileHash .\CueThread-windows-x64-Portable.zip` |
| Ubuntu 터미널 | `sha256sum CueThread-linux-x64.deb` |

[사용 가이드](guide.md) · [빌드와 배포](build.md) · [외부 구성 요소와 라이선스](third-party-notices.md)
