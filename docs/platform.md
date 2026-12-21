# CueThread 설치 및 플랫폼별 지원 범위

[최신 릴리스](https://github.com/purpleeddy/cue-thread/releases/latest)에서 운영체제에 맞는 파일 **하나**를 받으세요. 모델은 설치 파일에 포함되지 않습니다. 앱에서 처음 번역을 시작할 때 별도로 받습니다.

| 사용 환경 | 받을 파일 |
|---|---|
| macOS 26 이상 · Apple Silicon | `CueThread-macos-arm64.dmg` |
| Windows 11 x64 | `CueThread-windows-x64-Setup.exe` 또는 `CueThread-windows-x64-Portable.zip` |
| Ubuntu 24.04 x64 | `CueThread-linux-x64.deb` |

Intel Mac, Windows ARM64, Ubuntu ARM64용 설치 파일은 제공하지 않습니다.

Windows에서 창이 뜨지 않거나 모델을 설치해도 번역이 시작되지 않으면 [Windows 실행 진단](windows-check.md)에서 문제가 발생한 단계를 확인하세요.

## 설치 방법

### macOS

1. DMG를 열고 **CueThread**를 **Applications** 폴더로 드래그합니다.
2. Finder에서 CueThread 디스크를 추출한 뒤 **응용 프로그램** 폴더에서 앱을 엽니다.
3. **새 번역**에서 모델을 설치합니다. 모델을 실행하는 데 필요한 프로그램은 앱에 들어 있습니다.

Mac의 칩과 운영체제 버전은 **Apple 메뉴 → 이 Mac에 관하여**에서 확인하세요.

### Windows

시작 메뉴에서 실행하려면 **설치형**을 받으세요. 폴더에 압축을 풀고 바로 쓰려면 **포터블**을 받으세요.

- **설치형** — `Setup.exe`로 끝나는 파일을 실행합니다. 현재 사용자 계정에 설치됩니다. 제거할 때는 Windows **설정 → 앱 → 설치된 앱**에서 CueThread를 찾으세요.
- **포터블** — ZIP 전체를 로컬 드라이브에 풀고 폴더 안의 `CueThread.exe`를 실행합니다. 옆에 있는 DLL과 `resources` 폴더도 필요합니다. 업데이트할 때는 새 폴더에 압축을 푸세요.

두 버전은 같은 Windows 계정의 모델과 기록을 공유합니다. 포터블 폴더만 다른 PC로 복사하면 모델과 기록은 따라가지 않습니다. 설치형 앱을 제거해도 모델과 기록은 남습니다.

**0.1.0 또는 0.1.1에서 업데이트할 때**는 CueThread를 종료하고 평소처럼 설치 파일을 여세요. ‘관리자 권한으로 실행’은 사용하지 마세요. 설치 프로그램이 이전 버전을 제거한 뒤 새 버전을 설치합니다. 이전 설치를 확인할 수 없다는 안내가 나오면 Windows **설정 → 앱 → 설치된 앱**에서 CueThread를 제거하고 다시 설치하세요.

0.1.2는 Visual C++ 및 OpenMP 실행 파일을 함께 제공합니다. **WebView2 Runtime**은 Windows에 설치된 버전을 씁니다. 없으면 앱이 설치 여부를 묻습니다. 동의하면 Microsoft 설치 도구가 인터넷에서 내려받습니다.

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
| 누르는 동안만 마이크 켜기 | 오른쪽 Option 기본 | F8 기본 |
| 설치된 번역 모델 빠른 전환 | 지원 | 지원 |
| 영어 원문과 한국어 자막 표시 | 지원 | 지원 |
| 한국어 고정 및 영어·한국어 자동 인식 | 지원 | 영어 고정 |
| 한국어 음성의 영어 자막 | 지원 | 미지원 |
| 음성 인식 모델 | Qwen3-ASR 4비트·8비트, Whisper Small·Large v3 Turbo | CPU용 Qwen3-ASR, Whisper Small·Large v3 Turbo |
| 번역 모델 | Hy-MT3 1.8B·7B | Hy-MT3 1.8B·7B |
| 등록한 용어 활용 | 번역, Qwen3-ASR 영어 인식 | 번역 |
| 화자 구분 | 별도 설치 | 별도 설치 |
| 자막 저장과 제목 검색 | 지원 | 지원 |
| 녹음과 문장별 다시 듣기 | 지원 | 미지원 |

Windows와 Ubuntu 배포판은 CPU로 음성을 인식하고 번역합니다. 기기 분석에 그래픽 카드 정보가 표시돼도 GPU 가속을 사용하지 않습니다. 같은 모델도 기기 부하와 발화 속도에 따라 자막이 늦게 나올 수 있습니다.

## 말하기 단축키

**누르는 동안만**을 선택하고 번역을 시작하면 다른 앱에서도 쓸 수 있도록 단축키 등록을 시도합니다. 번역을 중지하면 등록이 해제됩니다. **이 창에서만**이 보이면 CueThread 창을 앞으로 가져오세요. [말할 때만 마이크 켜기](guide.md#말할-때만-마이크-켜기) · [전체 단축키](guide.md#단축키)

마이크 메뉴에서 사용 범위가 제한된 이유를 확인하고 키를 바꿀 수 있습니다. Mac에서 입력 모니터링 권한 없이 쓰려면 CueThread 창에서 오른쪽 Option을 누르거나 다른 앱에서도 쓸 수 있는 **F8**로 바꿔 보세요. 아래 표의 기능 키는 단독으로 쓰거나 Shift와 함께 쓸 수 있습니다.

| 운영체제 | 설정할 수 있는 키 | 다른 앱에서 쓰려면 |
|---|---|---|
| macOS | 오른쪽 Option·Control·Command 중 하나 또는 F1–F20 | 오른쪽 보조 키는 마이크 메뉴의 **권한 설정**을 눌러 **시스템 설정 → 개인정보 보호 및 보안 → 입력 모니터링**에서 CueThread를 허용하세요. 기능 키는 키보드 설정에 따라 Fn과 함께 눌러야 할 수 있습니다. |
| Windows | F1–F20 중 F12 제외 | 다른 프로그램에서 등록하지 않은 키를 고르세요. |
| Ubuntu | F1–F20 중 F12 제외 | X11에서는 키 충돌을 확인하세요. Wayland에서는 데스크톱의 전역 단축키 요청을 허용하고 실제로 배정된 키를 확인하세요. 지원하지 않는 환경에서는 앱 창에서만 쓸 수 있습니다. |

## 모델을 처음 받을 때

앱에서 **새 번역 → 추천 구성 설치**를 선택하세요. 아래 표는 기존 파일이 하나도 없을 때의 다운로드 용량입니다. 앱에는 기기에 맞춰 고른 구성이 표시됩니다.

| 구성 | Qwen3-ASR | Hy-MT3 | Mac | Windows·Ubuntu |
|---|---|---|---:|---:|
| 가볍게 | 0.6B | 1.8B Q4 | 2.36 GB | 3.23 GB |
| 균형 있게 | 0.6B | 1.8B Q8 | 2.92 GB | 3.79 GB |
| 인식 강화 | 1.7B | 1.8B Q4 | 3.82 GB | 6.05 GB |
| 정확도 우선 | 1.7B | 1.8B Q8 | 4.38 GB | 6.61 GB |
| 번역 강화 | 1.7B | 7B Q4 | 7.61 GB | 9.85 GB |
| 최고 사양 | 1.7B | 7B Q8 | 11.19 GB | 13.43 GB |

Mac은 8비트 인식 모델, Windows와 Ubuntu는 CPU용 모델을 기준으로 계산했습니다. 앱에 표시되는 **필요한 여유 공간**에는 설치용 예비 공간이 포함됩니다.

처음에는 기기의 현재 부하와 가용 메모리를 반영해 **예상 추천**을 표시합니다. Mac에서는 CPU와 Metal의 공유 메모리를 한 번만 계산합니다. Windows와 Ubuntu에서는 CPU 추론에 쓸 수 있는 코어와 시스템 메모리로 판단합니다. 설치 후에는 **성능 측정**으로 내장 음성을 재생해 결과를 확인할 수 있습니다. [기기별 추천 기준과 측정 결과](design/DEVICE_RECOMMENDATIONS.md)

[Whisper](guide.md#whisper-등-다른-모델을-쓰려면)는 **음성 인식** 목록에서 고를 수 있습니다. 호환되는 번역 모델이 이미 있다면 음성 인식 파일만 받습니다. Whisper Small은 약 190 MB, Large v3 Turbo는 약 874 MB입니다.

[화자 구분 모델](guide.md#화자-구분-모델) **WeSpeaker ResNet34 (VoxCeleb)**은 약 26.5 MB입니다. 필요할 때 **추천 구성**이나 **직접 선택**에서 따로 받으세요. 실시간 자막은 이 모델 없이도 사용할 수 있습니다.

## 저장 위치와 인터넷 연결

| 운영체제 | 기본 데이터 폴더 |
|---|---|
| macOS | `~/Library/Application Support/CueThread` |
| Windows | `%LOCALAPPDATA%\CueThread` |
| Ubuntu | `$XDG_DATA_HOME/CueThread` 또는 `~/.local/share/CueThread` |

번역 기록은 기본 데이터 폴더의 `Library`에, 모델은 `LocalModels`에 저장합니다. 이전 버전에서 설치한 화자 구분 모델은 `SpeakerModels`에 있을 수 있습니다. 모델 폴더를 열려면 상단 모델 메뉴에서 **추천 구성 및 설치 관리 → 설치 관리 → 모델 폴더 보기**를 선택하세요.

음성 인식과 번역은 기기에서 처리합니다. 모델 설치가 끝나면 인터넷 없이 번역할 수 있습니다. 모델을 받거나 이어받을 때 다운로드 서버는 연결 IP, 요청한 파일과 이어받을 위치를 볼 수 있습니다. 음성, 자막, 용어집과 기기 분석 결과는 보내지 않습니다.

macOS에서는 앱과 번역 서버가 기기 안의 전용 소켓으로 통신합니다. Windows와 Ubuntu에서는 같은 컴퓨터에서만 접근할 수 있는 `127.0.0.1`을 사용합니다. macOS에서 추론 작업에 적용하는 별도의 인터넷 통신 차단 정책은 Windows와 Ubuntu에는 적용되지 않습니다.

## 설치 파일 확인

macOS에서 Apple이 앱을 확인할 수 없다는 경고가 나타나면 실행을 중단하고 최신 릴리스의 공증 여부를 확인하세요. Windows와 Ubuntu 배포 파일에는 코드 서명이 없습니다. 운영체제나 조직의 보안 정책에 따라 실행이 제한될 수 있습니다.

파일이 온전히 내려받아졌는지 확인하려면 같은 릴리스의 `SHA256SUMS.txt`를 받으세요. 다운로드 폴더에서 아래 명령을 실행한 뒤 같은 파일 이름 옆의 해시와 비교합니다. 값이 다르면 해당 파일을 실행하지 말고 다시 받으세요.

| 환경 | 명령 |
|---|---|
| macOS 터미널 | `shasum -a 256 CueThread-macos-arm64.dmg` |
| Windows PowerShell | `Get-FileHash .\CueThread-windows-x64-Setup.exe` |
| Windows 포터블 | `Get-FileHash .\CueThread-windows-x64-Portable.zip` |
| Ubuntu 터미널 | `sha256sum CueThread-linux-x64.deb` |

[사용 가이드](guide.md) · [빌드와 배포](build.md) · [외부 구성 요소와 라이선스](third-party-notices.md)
