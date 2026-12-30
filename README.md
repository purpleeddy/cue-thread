# CueThread

회의나 영상의 영어 음성을 실시간으로 인식해 한국어 자막을 보여 줍니다. Mac에서는 [한국어와 영어가 섞인 회의](docs/guide.md#영어와-한국어가-번갈아-나오는-회의)도 원하는 한 언어로 볼 수 있습니다.<br>
기본 빌드와 배포판은 음성 인식과 번역을 모두 기기에서 처리하며, 음성과 자막을 외부로 전송하지 않습니다.

[다운로드](#다운로드) · [사용 가이드](docs/guide.md) · [단축키](docs/guide.md#단축키) · [지원 환경](docs/platform.md)

[![공개 화상회의 옆에 CueThread가 영어 원문과 한국어 번역을 표시하는 모습](docs/readme/meeting.gif)](docs/readme/meeting.mp4)

[소리와 함께 보기 · 25초 MP4](docs/readme/meeting.mp4) · [회의 영상 출처와 편집 내역](docs/third-party-notices.md#회의-영상)

## 작동 원리

CueThread는 시스템 소리와 마이크를 따로 처리합니다. 마이크에서는 말소리를 감지하고, 시스템 소리에서는 음량 변화를 살펴 클릭음 같은 잡음을 걸러 냅니다.

[![말소리 감지부터 번역 검토까지. 클릭음 구별, 영어 인식 결과가 바뀌는 과정, 숫자와 부정 표현 검토 예시.](docs/readme/pipeline.svg)](docs/readme/pipeline.svg)

## 실시간 자막 처리

기본 설정에서는 영어 원문이 먼저 나타나고, 번역이 끝나면 같은 자리에 한국어 자막이 추가됩니다. [화자 구분 모델](docs/guide.md#화자-구분-모델)을 설치하면 목소리 분석이 끝난 자막에 화자별 별명이 붙습니다.

[![원문 표시, 번역 요청, 검토, 자막 갱신 순서와 별도로 진행되는 화자 분석](docs/readme/sequence.svg)](docs/readme/sequence.svg)

[Rust 추론 구조와 실측 결과](docs/design/RUST_INFERENCE.md)에서 모델별 처리 방식과 음성 인식·번역 성능 측정 방법을 확인할 수 있습니다.

## 다운로드

| 운영체제 | 다운로드 |
| :--- | :--- |
| **macOS** 26 이상 · Apple Silicon | [.dmg][mac] |
| **Windows** 11 x64 | [Installer (.exe)][setup] · [Portable (.zip)][zip] |
| **Ubuntu** 24.04 x64 | [.deb][deb] |

[설치 방법](docs/platform.md) · [릴리스 노트](https://github.com/purpleeddy/cue-thread/releases/latest) · [SHA-256 체크섬][sha]

## 첫 번역 시작하기

1. **모델 설치**　새 번역에서 용량을 확인하고 모델을 설치하세요. **먼저 검사**가 보이면 [내장 음성으로 속도와 인식 결과를 확인](docs/guide.md#모델-관리)한 뒤 사용할 구성을 고르세요.
2. **소리 선택**　회의나 영상은 **시스템 소리**, 내 목소리는 **마이크**를 켭니다. 둘 다 켤 수 있습니다.
3. **번역 시작**　필요한 권한을 허용하고 **번역 시작**을 누릅니다.

말할 때만 마이크를 켜려면 마이크 옆 화살표에서 **누르는 동안만**을 고르세요. 번역 중 [단축키나 마이크 버튼](docs/guide.md#말할-때만-마이크-켜기)을 길게 누르면 마이크가 켜지고, 목소리 크기에 따라 단축키 아래 파형이 움직입니다.

상단에 **균형 있게 · 1.8B Q8**처럼 구성 이름과 번역 모델이 표시됩니다. 이름을 누르면 [음성 인식과 번역 모델](docs/guide.md#모델-관리)을 같은 메뉴에서 바꿀 수 있습니다. 처음 본 추천 화면을 다시 열려면 **추천 구성 및 설치 관리**를 누르세요.

모델을 추가하고 검증하는 과정은 [모델 목록과 업데이트](docs/design/MODEL_REGISTRY.md)에서 확인할 수 있습니다.

## License

[Apache License 2.0](LICENSE)

[mac]: https://github.com/purpleeddy/cue-thread/releases/latest/download/CueThread-macos-arm64.dmg
[setup]: https://github.com/purpleeddy/cue-thread/releases/latest/download/CueThread-windows-x64-Setup.exe
[zip]: https://github.com/purpleeddy/cue-thread/releases/latest/download/CueThread-windows-x64-Portable.zip
[deb]: https://github.com/purpleeddy/cue-thread/releases/latest/download/CueThread-linux-x64.deb
[sha]: https://github.com/purpleeddy/cue-thread/releases/latest/download/SHA256SUMS.txt
