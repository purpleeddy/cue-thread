# CueThread

CueThread는 시스템 소리와 마이크에서 들리는 영어를 한국어 자막으로 보여 주는 데스크톱 앱입니다. 영어 원문을 함께 보고, 화자를 구분하고, 번역 기록을 기기에 저장할 수 있습니다.

음성 인식과 번역은 기기에서 처리합니다. 모델은 사용자가 설치를 선택하면 내려받습니다. 음성과 자막은 외부 서버로 보내지 않습니다.

## 시작하기

Apple Silicon Mac과 macOS 26 이상을 지원합니다. Windows 11과 Ubuntu 24.04는 시험 단계입니다. [플랫폼별 지원 범위와 실행 방법](docs/platform.md)을 확인하세요.

1. 앱에서 기기에 맞는 추천 모델을 확인하고 설치합니다.
2. **새 번역**에서 시스템 소리나 마이크를 선택하고 필요한 권한을 허용합니다.
3. **번역 시작**을 누릅니다. 번역을 마치면 **저장하고 홈으로**를 눌러 기록을 남깁니다.

Mac에서 영어 질문과 한국어 답변이 번갈아 나오는 회의는 **설정 → 음성 인식 언어 → 영어·한국어 자동**을 선택하세요. 영어만 사용하는 회의의 기본값은 **영어 고정**입니다.

## 음성 인식·번역 최적화

CueThread는 모델 가중치를 그대로 유지합니다. 앱이 잡음을 걸러 내고 발언 경계를 판단해 화자를 구분합니다. 번역할 때는 필요한 앞 문장을 참고하고, 결과에서 숫자와 단위가 제대로 옮겨졌는지 확인합니다.

## macOS에서 빌드하기

Rust 1.89 이상, macOS 26 SDK가 포함된 Xcode, CMake, Homebrew의 arm64 Python 3.12가 필요합니다. 먼저 [런타임 빌드 안내](support/models.README.md)에 따라 음성 인식과 화자 구분용 환경을 준비하세요.

```sh
cargo test --locked
CUETHREAD_APP_OUTPUT=dist/CueThread.app bash support/build-app.sh
open dist/CueThread.app
```

[사용 및 개발 가이드](docs/guide.md) · [외부 자료와 라이선스](docs/third-party-notices.md)
