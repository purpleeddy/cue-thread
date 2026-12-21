# CueThread Windows 실행 진단

## 실행 전

작업을 저장하고 CueThread를 닫아 주세요. [진단 스크립트](../support/Check-CueThread.ps1)를 저장한 폴더에서 PowerShell을 여세요.
관리자 권한이 필요하지 않습니다. 회사 정책으로 스크립트 실행이 차단된 경우
보안 설정을 변경하지 말고 아래의 화면 확인 항목을 이용하세요.

~~~powershell
# 기본 설치 위치에서 실행
.\Check-CueThread.ps1

# 포터블 또는 다른 위치에서 실행
.\Check-CueThread.ps1 -Exe "C:\설치한 폴더\CueThread.exe"
~~~

신뢰할 수 있는 CueThread 실행 파일만 지정하세요.
이 도구는 창 표시 검사와 설치된 모델 상태 조회를 순서대로 실행합니다. 창 검사에 실패하면 모델 조회는 건너뜁니다.
모델을 받거나 마이크와 시스템 소리를 녹음하지 않습니다.
출력은 로컬 창에서만 보입니다. 외부에 자동으로 전송하지 않습니다.
앱 버전, 운영체제, 기기 정보와 모델 상태가 포함되므로 공유 전 확인하세요.

## 결과 해석

| stage | 다음 단계 |
|---|---|
| `check_webview2` | WebView2 관련 오류입니다. Windows의 설치된 앱에서 Microsoft Edge WebView2 Runtime을 확인하세요. |
| `window_failed` | 앱 창 검사에 실패했습니다. 포터블 ZIP 전체를 풀었는지, resources 폴더가 있는지 확인하세요. |
| `model_scan_failed` | 모델 목록을 읽지 못했습니다. 설치 상태나 모델 저장 위치, 접근 권한을 확인하세요. |
| `model_folder_unavailable` | 모델 저장 폴더와 접근 권한을 확인하세요. |
| `trial_available` | 기본 추천이 없지만 검사 후보가 있습니다. 앱에서 속도를 검사한 뒤 적용 여부를 결정하세요. |
| `previous_model_test_limited` | 이전 검사에서 처리 여유가 적었습니다. 검사 후보가 있으면 비교하세요. |
| `check_current_resources` | 이전에 검사했더라도 지금은 권장 조건을 확인할 수 없습니다. 다른 작업을 줄이고 기기를 다시 분석하세요. |
| `no_active_install` | 선택한 모델 구성이 없거나 아직 설치되지 않았습니다. |
| `previous_model_test_failed` | 이전 모델 검사에서 실패했습니다. 앱의 설치 확인 후 다시 측정하세요. |
| `previous_model_test_slow` | 이전 검사에서 지연이 관측됐습니다. 아래의 작은 조합을 비교해 보세요. |
| `needs_builtin_test` | 측정 기록이 없습니다. 설치 관리에서 성능을 측정하세요. |
| `check_live_input_and_latency` | 창과 모델 조회를 통과했습니다. 실제 입력 장치와 자막 지연은 별도로 확인해야 합니다. |

## 화면 확인 항목
1. Windows 버전과 CueThread 버전, 설치형 또는 포터블 여부
2. 어디까지 진행되는지 확인해 주세요. 창 열기 → 모델 설치 → 성능 측정 → 번역 시작 → 자막 표시
3. 저사양 PC에서 Whisper Small과 Hy-MT3 1.8B Q4가 검사 후보로 표시되면 속도를 먼저 확인하세요.
   설치 후 실제 선택 모델 이름도 확인하세요. 화자 구분 없이 시스템 소리 하나로 영어 음성부터 비교하세요.
4. 성능 측정 결과와 오류 문구만 기록하세요. 개인 대화, 녹음, 계정 정보는 필요하지 않습니다.

이 스크립트의 출력 분기는 PowerShell 7과 모의 앱으로 검증했습니다.
Windows 실기와 이전 앱 버전에서는 아직 확인하지 않았습니다.
