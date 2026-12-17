# CueThread 빌드와 배포

## Mac 빌드

유효한 Developer ID Application 인증서가 하나면 자동으로 사용합니다. 여러 개라면 `CUETHREAD_SIGN_IDENTITY`에 사용할 인증서의 SHA-1 지문을 지정하세요. 인증서가 없거나 값이 `-`이면 임시 서명하므로 업데이트 때 권한을 다시 요청할 수 있습니다. 같은 팀과 번들 ID를 유지하세요. 임시 서명에서 전환한 후 첫 실행에서는 시스템 오디오와 마이크를 각각 다시 허용해야 할 수 있습니다. 이 로컬 빌드는 공증하지 않습니다.

개발용 빌드에는 Rust 1.89 이상, CMake, macOS 26 SDK를 갖춘 Xcode, Homebrew arm64 Python 3.12 및 기존 고정 버전의 두 개발용 런타임이 필요합니다. [런타임 패키징](../support/models.README.md)을 참고하세요.

~~~sh
cargo test --locked
python3 -B -m unittest discover -s tests
xcrun swift -suppress-warnings tests/ui/test_setup.swift --wk
CUETHREAD_APP_OUTPUT=dist/CueThread.app bash support/build-app.sh
open dist/CueThread.app
~~~

모델 준비와 실제 한국어 출력은 터미널에서도 확인할 수 있습니다.

`--benchmark-installed accurate`는 설치된 ‘정확도 우선’ 구성을 내장 음성으로 측정하고 추천에 쓸 결과를 이 기기에 저장합니다. 사용 중인 모델은 바꾸지 않습니다.

~~~sh
dist/CueThread.app/Contents/MacOS/CueThread --model-report
dist/CueThread.app/Contents/MacOS/CueThread --model-status
dist/CueThread.app/Contents/MacOS/CueThread --benchmark-installed accurate
dist/CueThread.app/Contents/MacOS/CueThread --check-local-translation
~~~

## Windows와 Ubuntu 빌드

대상 OS에서 Rust 1.89 이상, Python 3.12, uv, Git, CMake와 C++ 빌드 도구를 준비합니다. Ubuntu의 시스템 패키지는 [DEB 의존성 목록](../support/package-linux.sh)을 확인하세요. 아래 빌드는 패키지 의존성과 서버 소스만 준비합니다. 모델이나 사용자 데이터를 포함하지 않습니다.

```sh
git clone https://github.com/ggml-org/llama.cpp.git target/llama-portable
git -C target/llama-portable checkout 1579b02545274244eb159d204218d8dfab37baf0
python support/build_portable.py target/llama-portable --output dist/local-test
```

Windows는 Visual Studio의 x64 C++ 빌드 도구와 재배포용 CRT·OpenMP 파일이 필요합니다. `support/windows_runtime.py`에서 .NET 버전과 해시를 고정합니다. 패키지를 만들 때 WebView2 설치 도구의 Microsoft 서명을 확인합니다. 앱에 포함한 런타임은 자동으로 업데이트되지 않으므로 배포 전에 보안 업데이트를 확인하고 버전과 해시를 함께 갱신하세요. pywebview를 바꿀 때는 Windows 폴더 선택 대화상자 호환 코드도 확인하세요.

Windows 빌드에서 `CueThread.exe --check-window`는 모델을 설치하거나 오디오를 캡처하지 않고 실제 창을 연 뒤 화면에서 준비 신호를 받으면 종료합니다. PowerShell에서는 `(Start-Process .\CueThread.exe -ArgumentList '--check-window' -Wait -PassThru).ExitCode`로 결과를 확인합니다. 성공하면 0입니다.

Ubuntu에서는 `python3`을 사용합니다. 빌드 출력 폴더는 새 경로를 지정합니다. 실행 파일에 `--model-report`를 주면 기기와 모델 목록을 로컬에서 검사합니다. 설치 후 `--model-status`, `--check-local-translation`, `--replay-pcm support/sample.pcm`으로 확인할 수 있습니다. `--activate-installed`는 사용자 선택을 변경하므로 테스트할 때는 별도 절대 경로를 `CUETHREAD_MODEL_HOME`으로 지정합니다.


## GitHub Actions 빌드

| 시점 | 실행 내용 |
|---|---|
| `develop` 푸시 | 열린 PR이 없으면 실행하지 않습니다. |
| `main` 대상 PR 생성·수정 | [PR checks](../.github/workflows/checks.yml)에서 Rust 형식, JavaScript 문법, Python 단위 테스트를 검사합니다. |
| `main` 병합·푸시 | [Desktop builds](../.github/workflows/build.yml)에서 macOS, Windows, Ubuntu 앱을 빌드하고 검사합니다. 문서, 릴리스 노트, 배포 도구 등 제외 목록의 파일만 바뀌면 실행하지 않습니다. |
| 소유자가 `vX.Y.Z` 태그를 푸시 | [Release tag](../.github/workflows/tag.yml)가 서명과 정식 릴리스를 요청합니다. 기존 빌드 파일을 사용합니다. |

### 정식 릴리스

[버전별 릴리스 노트](../.github/release-notes)에는 사용자가 체감할 변경 사항만 한국어로 작성합니다. 예를 들어 `v0.1.1`은 [v0.1.1.md](../.github/release-notes/v0.1.1.md)를 사용합니다. 다운로드 표와 가이드 링크는 공통 템플릿에서 자동으로 붙입니다. 해당 버전의 파일이 없거나 비어 있으면 서명 전에 중단합니다.

1. 릴리스 노트를 작성합니다. `Cargo.toml`과 `support/Info.plist`의 버전이 일치하는지 확인한 뒤 PR을 병합합니다. 병합 커밋 메시지에 `[skip ci]`를 넣으면 빌드가 생략됩니다.
2. 세 플랫폼 빌드가 모두 성공했는지 확인합니다. 문서만 바뀌었다면 이전 `main` 빌드를 재사용합니다. 아티팩트 보관 기간은 5일입니다. 만료됐으면 **Desktop builds → Run workflow**에서 `main`을 다시 빌드합니다.
3. 최신 `main` 커밋에 버전 태그를 만들어 푸시합니다. 예를 들어 버전이 0.1.1이면 태그는 `v0.1.1`입니다. 설치 파일 검토는 태그를 올리기 전에 마칩니다.

**GitHub에서 초안의 Publish release 버튼을 누르지 마세요.** 태그를 푸시하면 서명과 파일 첨부가 끝난 뒤 자동으로 공개됩니다. 먼저 공개하면 기존 릴리스를 보호하기 위해 서명 작업이 중단되고 소스 코드만 표시됩니다.

서명 전에 태그와 최신 `main` 커밋, 앱 버전을 대조합니다. 최근 성공한 `main` 빌드가 이전 커밋이면 두 커밋 사이의 변경 파일을 검사합니다. 앱 소스, 의존성, 패키징 스크립트나 빌드 단계가 달라졌다면 서명하지 않습니다. `build.yml`만 수정해 빌드 단계를 바꾼 경우 **Desktop builds**를 수동으로 실행하세요.

macOS 앱과 DMG에 서명한 뒤 설치 파일 네 개와 `SHA256SUMS.txt`를 초안에 올립니다. GitHub의 파일 해시와 로컬 계산값을 대조하고 태그와 `main`이 그대로인지 확인한 뒤 공개합니다. [릴리스 본문](../.github/packaging/release.md)의 다운로드 링크에는 파일 해시 일부가 들어갑니다.

빌드가 끝나기 전에 태그를 올렸다면 같은 커밋의 빌드 성공 후 **Release tag**를 다시 실행합니다. 같은 태그의 공개 릴리스가 있으면 중단합니다. 초안은 대상이 `main`이고 제목과 본문이 템플릿에서 생성한 내용과 일치하며 첨부 파일이 없는 경우에만 이어서 사용합니다. 초안의 문서 링크에는 태그를 쓰고 게시할 때 빌드 커밋으로 고정합니다. 업로드가 실패하면 초안과 로그를 확인하고, 실패한 초안만 정리한 뒤 다시 실행하세요. 공개된 버전은 새 태그로 갱신합니다.

| 아티팩트 | 용도 |
|---|---|
| `CueThread-macos-arm64` | Apple Silicon 테스트용 임시 서명 앱 |
| `CueThread-linux-x64` | Ubuntu 24.04 x64 설치형 DEB |
| `CueThread-windows-x64` | Windows 설치형 EXE와 포터블 ZIP |
| `CueThread-macos-arm64-signed` | Developer ID로 서명한 앱이 담긴 서명된 DMG |

릴리스 파일을 검증하려면 같은 버전의 `SHA256SUMS.txt`를 받으세요. macOS 터미널에서 `shasum -a 256 CueThread-macos-arm64.dmg`를 실행하거나 Windows PowerShell에서 `Get-FileHash .\CueThread-windows-x64-Setup.exe`를 실행한 뒤 해당 파일의 값과 비교하세요. 포터블은 파일 이름을 `CueThread-windows-x64-Portable.zip`으로 바꾸세요.

### macOS 서명

저장소 소유자가 Actions에서 **Sign macOS → Run workflow**를 열고 main을 선택합니다. 입력란에 main의 Desktop builds 실행 ID를 넣습니다. 실행 주소의 `/actions/runs/` 뒤에 표시되는 숫자입니다. [서명 작업](../.github/workflows/sign.yml)은 해당 실행의 세 플랫폼 빌드가 모두 성공했고 빌드에 사용한 파일이 현재 main과 동일한지 확인한 후 별도 러너에서 앱과 DMG를 차례로 서명합니다. DMG를 읽기 전용으로 열어 앱 서명과 응용 프로그램 폴더 링크를 검사합니다.

개발자 인증서와 개인 키를 포함하는 암호화된 PKCS#12의 Base64 값은 `macos-signing` 환경의 `MACOS_CERTIFICATE_P12`, 암호는 `MACOS_CERTIFICATE_PASSWORD` Secret으로 관리합니다. 환경에서는 main 브랜치만 허용합니다. 인증서 갱신 시 두 값을 함께 교체합니다. 서명 단계 종료 시 임시 키체인을 삭제합니다. 저장소가 공개되거나 협업자가 추가되면 환경 승인자와 main 보호 규칙을 재검토하세요.

이미 서명한 DMG가 릴리스 초안에 있으면 **Sign macOS → Run workflow**에서 빌드 실행 ID를 비우고 초안의 숫자 ID와 검토한 DMG의 SHA-256(64자리)을 입력합니다. 이 경로는 파일 해시를 대조한 후 공증과 검증만 수행합니다. 결과는 5일간 Actions에 보관하며 초안을 변경하거나 공개하지 않습니다.

빌드 실행 ID로 요청한 수동 서명은 공증과 릴리스 게시를 생략합니다. 태그로 자동 배포할 때는 서명한 DMG를 Apple에 제출합니다. `macos-signing` 환경에 App Store Connect 팀 API 키 파일(.p8)을 Base64로 인코딩한 값(`APPLE_API_KEY_P8`), 키 ID(`APPLE_API_KEY`), 발급자 ID(`APPLE_API_ISSUER`)를 각각 Secret으로 등록하세요. 키 파일을 저장소에 넣지 마세요.

Apple이 승인하면 DMG에 공증 티켓을 첨부하고 Gatekeeper로 DMG와 내부 앱을 확인합니다. 이 검사에 통과한 파일로 SHA-256을 계산합니다. 공증이나 검증에 실패하면 게시하지 않습니다.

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

[아키텍처와 코드 작성 기준](design/ARCHITECTURE.md) · [macOS 자막 처리 구조도](pipeline.html) · [실행 환경 패키징](../support/models.README.md)
