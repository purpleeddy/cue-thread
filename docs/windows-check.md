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

# 개발 빌드에서 음성 자동 인식으로 영어 번역을 검사했던 경우
.\Check-CueThread.ps1 -Target en

# 개발 빌드에서 음성 자동 인식으로 한국어 번역을 검사했던 경우
.\Check-CueThread.ps1 -Target ko

# 개발 빌드에서 시스템 소리와 마이크를 함께 쓰고 영어 음성을 한국어로 번역한 경우
.\Check-CueThread.ps1 -Target ko -Recognition en -Inputs 2
~~~

신뢰할 수 있는 CueThread 실행 파일만 지정하세요. 실행 파일을 확인할 수 없거나 앱이 이미 실행 중이면 `window.status`와 `models.status`가 모두 `skipped`로 표시됩니다. 이때는 두 검사를 진행하지 않습니다.
준비가 끝나면 창 표시 검사(`--check-window`)와 설치된 모델 상태 조회(`--model-report`)를 순서대로 실행합니다. 창 검사에 실패하면 모델 조회는 건너뜁니다.
모델을 받거나 선택을 바꾸지 않습니다. 음성을 녹음하거나 새로 번역 속도를 측정하지도 않습니다.
출력은 로컬 창에서만 보입니다. 외부에 자동으로 전송하지 않습니다.
앱 버전, 운영체제, 컴퓨터 사양과 모델 상태가 포함되므로 공유 전 확인하세요.

개발 빌드에서는 `models.x64`에 앱이 현재 사용할 수 있는 CPU 명령어를 표시합니다. `avx`, `avx2`, `f16c`, `fma`, `bmi2`, `sse42`(SSE4.2) 중 `false`인 항목은 모델 설정의 **시스템 정보** 아래에도 표시됩니다. 이전 버전에서는 일부 또는 전체 항목이 없을 수 있습니다.

엔진 빌드에 따라 필요한 명령어가 다릅니다. 이 정보만으로 실행 실패의 원인을 판정하거나 모델 선택을 제한하지 않습니다. 실제로 작동하는지 확인하려면 **설치한 모델**에서 해당 구성의 **성능 측정**을 누르세요.

## 결과 해석

개발 빌드의 **전체 모델**과 **설치한 모델** 탭은 0.1.2 배포본에서 각각 **직접 선택**, **설치 관리**입니다.

| stage | 다음 단계 |
|---|---|
| `exe_unavailable` | 실행 파일을 확인하지 못했습니다. 설치 위치와 읽기 권한을 확인하세요. 포터블은 ZIP 전체를 풀고 `-Exe`에 바로 가기나 링크 대신 실제 `CueThread.exe`의 전체 경로를 지정하세요. |
| `app_running` | CueThread가 실행 중입니다. 작업을 저장하고 앱을 완전히 종료한 뒤 다시 검사하세요. |
| `check_webview2` | WebView2 관련 오류입니다. Windows의 설치된 앱에서 Microsoft Edge WebView2 Runtime을 확인하세요. |
| `window_failed` | 앱 창 검사에 실패했습니다. 포터블 ZIP 전체를 풀었는지, resources 폴더가 있는지 확인하세요. |
| `language_options_unavailable` | 요청한 언어 조건을 확인할 수 없습니다. 언어 옵션을 빼고 실행한 뒤 앱에서 해당 번역 방향의 검사 결과를 확인하세요. |
| `input_count_unavailable` | 요청한 입력 수를 확인할 수 없습니다. 앱에서 실제 사용한 입력 수와 해당 조건의 기록을 확인하세요. |
| `model_scan_failed` | 모델 목록이나 선택 정보를 확인하지 못했습니다. 앱에서 모델 선택 상태, 저장 위치와 접근 권한을 확인하세요. |
| `model_folder_unavailable` | 모델 저장 폴더와 접근 권한을 확인하세요. |
| `trial_available` | 기본 추천이 없지만 검사 후보가 있습니다. 앱에서 속도를 검사한 뒤 적용 여부를 결정하세요. |
| `sample_content_warning` | 샘플의 숫자나 핵심 표현을 확인하지 못했습니다. 다른 구성과 비교하세요. |
| `sample_translation_unverified` | 샘플에서 번역 언어나 내용을 확인하지 못했습니다. **설치한 모델**에서 다시 측정하세요. |
| `previous_sessions_delayed` | 최근 사용 중 지연이 반복됐습니다. `usage_warning`이 `recognition`이면 음성 인식을, `translation`이면 번역을 더 가벼운 모델로 바꿔 비교하세요. |
| `previous_model_test_limited` | 이전 검사에서 처리 여유가 적었습니다. 검사 후보가 있으면 비교하세요. |
| `check_current_resources` | 이전에 검사했더라도 지금은 권장 조건을 확인할 수 없습니다. 다른 작업을 줄이고 기기를 다시 분석하세요. |
| `no_active_install` | 선택한 모델 구성이 없거나 아직 설치되지 않았습니다. |
| `model_files_changed` | 현재 파일과 이전 검사 기록이 일치하지 않습니다. **설치한 모델**에서 다시 측정하세요. |
| `previous_model_test_failed` | 이전 모델 검사가 중단됐습니다. 아래에서 `failure_stage`와 `failure_code`를 확인하세요. |
| `previous_model_test_slow` | 이전 검사에서 지연이 관측됐습니다. 아래의 작은 조합을 비교해 보세요. |
| `needs_builtin_test` | 측정 기록이 없습니다. **설치한 모델**에서 **성능 측정**을 누르세요. |
| `check_live_input_and_latency` | 창과 모델 조회를 통과했습니다. 실제 입력 장치와 자막 지연은 별도로 확인해야 합니다. |

## 어디서 멈췄는지 확인하기

먼저 맨 위의 `stage`를 확인하세요. 세부 정보가 있으면 `failure_stage`에 검사 단계가, `failure_code`에 확인된 사유가 표시됩니다.
창과 목록 조회 결과는 이번 실행을 기준으로 합니다. 모델 실행 결과는 앱에서 마지막으로 검사한 기록입니다.
언어 옵션을 빼면 기존 앱의 기본 조건으로 조회합니다. 일반적으로 영어 음성을 한국어로 번역하는 조건입니다. `-Target`을 지정하면 자동 인식 기록을 조회합니다. 음성 인식을 고정한 경우에는 `-Target en -Recognition ko` 또는 `-Target ko -Recognition en`을 사용하세요.

최근 사용 기록은 기본적으로 입력 하나를 기준으로 조회합니다. 시스템 소리나 마이크 중 하나만 사용했다면 `-Inputs 1`, 둘 다 사용했다면 `-Inputs 2`를 지정하세요. 내장 음성 검사는 항상 입력 하나와 화자 구분을 끈 조건에서 실행합니다. `sample_scope`가 `single_input`이면 입력 두 개를 사용한 실제 지연은 `usage_warning`과 함께 확인하세요.

조회된 번역 언어, 음성 인식 조건과 입력 수는 각각 `models.route.target`, `models.route.recognition`, `models.route.inputs`에 표시됩니다. `models.summary.speaker`는 화자 구분 모델의 설치 여부이고 `models.summary.speaker_enabled`는 실제 사용 설정입니다. 이전 버전에서 제공하지 않는 값은 `null`로 표시됩니다.

요청한 언어나 입력 수를 확인할 수 없으면 모델 진단을 중단합니다. 이전 버전에서 옵션을 지원하지 않아 `model_scan_failed`가 나오면 언어와 입력 수 옵션을 모두 빼고 기본 조건을 확인하세요.

| `failure_stage` | 확인할 내용 |
|---|---|
| `window_startup` | 창을 여는 단계입니다. `webview2`면 WebView2 Runtime을 확인하세요. 아직 모델을 검사하지 않았습니다. |
| `model_scan` | 모델 목록, 선택 정보 또는 요청한 조건을 확인하지 못했습니다. 위의 `stage`에 따라 확인하세요. |
| `verification` | `file_access`면 저장 위치와 권한을 확인하세요. `files_changed`면 현재 파일로 다시 검사하세요. `files_missing` 또는 `integrity`면 **설치한 모델**에서 누락되거나 손상된 파일을 확인하세요. |
| `resources` | `insufficient_memory`면 전체 메모리가 검사 기준에 못 미칩니다. 더 작은 구성을 비교하세요. `insufficient_headroom`이면 다른 작업을 마친 뒤 다시 분석하세요. 검사를 보류해도 이전 측정 기록은 유지됩니다. |
| `runtime_startup` | 모델을 불러오기 전에 엔진을 확인하는 단계입니다. `recognition_unavailable`은 음성 인식, `translation_unavailable`은 번역 엔진을 확인하지 못했다는 뜻입니다. 앱의 **다시 분석**을 누르고 문제가 반복되면 설치 파일을 확인하세요. |
| `recognition_load`, `translation_load` | 음성 인식 또는 번역 모델을 준비하다 멈췄습니다. 다른 앱을 닫고 해당 모델의 설치 상태를 확인한 뒤 다시 검사하세요. |
| `recognition_inference` | 내장 음성을 인식하는 단계입니다. `no_transcript`면 최종 인식 결과가 없었습니다. 음성 인식 모델을 다시 검사하세요. |
| `translation_inference` | 샘플 문장을 번역하는 단계입니다. 번역 모델을 다시 검사하세요. |

`timeout`은 해당 단계에서 응답을 기다리는 시간이 지났다는 뜻입니다. 모델 검사에서 반복되면 해당 단계의 더 작은 모델과 비교하세요.
`unknown`, 빈 값 또는 항목이 없는 이전 기록은 세부 원인을 확인할 수 없는 경우입니다. 이 정보만으로 메모리 부족이나 파일 손상을 단정할 수 없습니다.

`models.profiles`에는 비교용 구성의 기록도 있습니다. `models.summary.active`는 설치한 기본 구성입니다. 번역 모델을 빠르게 전환했다면 저장된 선택을 반영한 `models.summary.assessed`와 `id`가 같은 행을 확인하세요. 진단은 이 행을 기준으로 합니다. 이전 버전에서 `assessed`가 `null`이면 기본 구성만 진단하므로 앱에서 실제 선택한 번역 모델도 확인하세요.
`expired`가 표시된 행의 세부 사유는 이전 파일에 관한 기록입니다. 파일 확인 단계에서 끝난 작업은 앱에서 바로 확인하세요. 실행 검사를 시작하지 않았다면 새 측정 기록이 남지 않습니다.

## 화면 확인 항목
1. Windows 버전과 CueThread 버전, 설치형 또는 포터블 여부
2. 어디까지 진행되는지 확인해 주세요. 창 열기 → 모델 설치 → 성능 측정 → 번역 시작 → 자막 표시
3. 저사양 PC에서 Whisper Small과 Hy-MT3 1.8B Q4가 검사 후보로 표시되면 속도를 먼저 확인하세요.
   설치 후 실제 선택 모델 이름도 확인하세요. 화자 구분 없이 시스템 소리 하나로 영어 음성부터 비교하세요.
4. 성능 측정 결과와 오류 문구만 기록하세요. 개인 대화, 녹음, 계정 정보는 필요하지 않습니다.

이 스크립트의 출력 분기는 PowerShell 7과 모의 앱으로 검증했습니다.
Windows 실기와 이전 앱 버전에서는 아직 확인하지 않았습니다.

## Whisper Small이 보이지 않을 때

**전체 모델 → 음성 인식**에서 **Whisper Small Q5_1**을 찾으세요. 목록에 없으면 **설치된 구성만**을 끄고 검색어를 지우세요. 번역 모델은 **Hy-MT3 1.8B Q4_K_M**이 가장 작습니다. 두 모델을 모두 처음 받으면 약 1.54 GB를 다운로드합니다. 검사에는 약 3.43 GiB의 여유 메모리가 필요합니다.

진단 결과에서 `wsmall_hy18q4`가 어디에 표시되는지 확인하세요.

| 진단 항목 | 의미 |
|---|---|
| `models.summary.recommended` | 전체 메모리, 코어 수와 유효한 검사 결과를 바탕으로 추천하는 구성입니다. |
| `models.summary.memory_saver` | 저사양 PC에서 먼저 검사할 수 있도록 보여 주는 구성입니다. |
| `models.summary.trial` | 진단 시점에 여유 메모리, CPU 부하, 디스크 조건을 확인한 검사 후보입니다. |
| `models.summary.alternative` | 현재 여유 메모리가 적을 때 비교할 수 있는 다른 구성입니다. 사용 중인 모델은 그대로 유지됩니다. |

`models.profiles`의 해당 행에서 `in_comparison`이 `true`면 **추천 구성** 탭에 보입니다. `false`면 **전체 모델**에서 찾으세요. `null`이면 이 앱 버전에서 목록을 확인할 수 없습니다.

- `test_blocked`이면 전체 메모리가 검사 기준보다 적습니다.
- `test_deferred`이면 현재 여유 메모리나 CPU 부하를 확인한 뒤 다른 작업을 줄이고 **다시 분석**을 누르세요.
- `manual_test`이면 CPU 부하를 확인할 수 없어 자동 제안은 보류합니다. 메모리가 충분할 때 직접 검사할 수 있습니다.
- `expired`이면 파일을 다시 설치했거나 이전 측정과 같은 파일인지 확인할 수 없습니다. 이전 경고는 새 검사까지 남습니다.

0.1.2 배포본에서는 **다운로드 후 검사**를 눌러도 아무 반응이 없을 수 있습니다. 개발 빌드에서 수정했습니다. 검사 후에는 **이 구성 사용**을 눌러야 기본 구성이 바뀝니다.

## 내장 음성으로 새로 측정하기

[측정 스크립트](../support/Measure-CueThread.ps1)는 Windows 11 x64 개발 빌드에서 **영어 고정 인식 → 한국어 번역**으로 내장 음성 두 개를 재생합니다. 입력은 하나이고 화자 구분은 끕니다. 마이크나 시스템 소리를 녹음하지 않습니다. 먼저 위의 `Check-CueThread.ps1`로 창이 열리는지 확인하고 앱을 종료하세요.

이미 앱에서 모델을 설치했다면 아래 두 명령 중 하나를 고르세요. 포터블은 `-Exe` 뒤에 신뢰할 수 있는 실행 파일의 전체 경로를 적으세요. 기본 설치 위치라면 `-Exe`와 경로를 생략합니다.

~~~powershell
# 현재 설치한 파일에서 기준 구성만 임시 복사하여 검사
.\Measure-CueThread.ps1 -Exe "C:\CueThread\CueThread.exe" -CopyInstalled

# 같은 번역기로 기준 구성과 설치된 시험용 인식기를 순서대로 비교
.\Measure-CueThread.ps1 -Exe "C:\CueThread\CueThread.exe" -CopyInstalled -Compare
~~~

`-CopyInstalled`는 앱에 설정된 모델 폴더를 읽고 `%LOCALAPPDATA%\CueThread-Measure-<임의 값>`에 필요한 파일만 복사합니다. PowerShell에 `CUETHREAD_MODEL_HOME`이 설정돼 있으면 앱과 마찬가지로 이 위치를 먼저 사용합니다. 로컬 드라이브의 절대 경로만 허용합니다.

기준 구성은 약 1.54 GB, 네 구성을 모두 비교하면 약 2.92 GB와 작업 공간 64 MiB가 필요합니다. 번역 파일은 한 번만 복사합니다. 정상 종료와 검사 오류 시 임시 파일을 정리합니다. 창을 강제로 닫거나 `cleanup`이 `incomplete`라면 임시 폴더가 남았는지 확인하세요.

복사 없이 반복 측정하려면 `%LOCALAPPDATA%\CueThread-Measure\components`에 검사할 인식기 폴더와 `hy18q4` 폴더만 따로 준비하고 `-CopyInstalled`를 빼세요. 이때는 전용 폴더에 측정 기록이 남습니다. 앱의 모델 보관 위치나 연결된 폴더를 검사 전용으로 사용하지 마세요. 기본 선택, 사용 기록, 다운로드 중인 파일은 복사하지 않습니다.

| 순서 | 음성 인식 | 구성 ID | 필요한 여유 메모리 |
|---|---|---|---:|
| 1 | Small Q5_1 | `wsmall_hy18q4` | 약 3.43 GiB |
| 2 | Small Q8_0 | `wsmallq8_hy18q4` | 약 3.50 GiB |
| 3 | Medium Q5_0 | `wmediumq5_hy18q4` | 약 3.76 GiB |
| 4 | Large v3 Turbo Q5_0 | `turboq5_hy18q4` | 약 3.79 GiB |

메모리가 8 GB인 PC에서도 **당시 여유 메모리**와 CPU 부하를 확인합니다. Windows에서 MX250 등 외장 GPU의 메모리는 합산하지 않습니다. 번역은 모두 Hy-MT3 1.8B Q4_K_M을 씁니다. 앱의 `--benchmark-installed`가 실행 전에 파일의 SHA-256을 검증합니다. 스크립트는 파일을 내려받거나 사용 중인 구성을 바꾸지 않습니다. 시험용 구성은 검사에 통과해도 자동으로 추천되지 않습니다.

결과 JSON에서 먼저 `stage`를 보고 `profiles`의 각 행을 확인하세요. 모든 요청이 새로 측정됐을 때만 `sample_ok` 또는 `sample_warning`이 표시됩니다. `incomplete`이면 검사하지 못한 구성이 있습니다.

- `sample_ok`와 `sample_warning`에는 `sample`이 있습니다. `asr_ratio`는 음성 길이에 대한 인식 시간 비율이고 `first_ms`는 말하기 시작부터 첫 번역까지, `final_ms`는 발화가 끝난 뒤부터 최종 번역까지 걸린 시간입니다. `warm_ms`는 모델 준비 시간입니다. `content_issue`가 있으면 숫자와 핵심 표현을 다시 확인하세요.
- `tester_unavailable`이면 전용 폴더와 실행 권한을 확인하세요. `source_unavailable`이면 앱의 모델 저장 위치를 확인하세요. `unsafe_store`이면 설정 파일, 링크, 이전 설치 백업이 없는 별도 전용 폴더를 사용하세요.
- `not_installed`는 필요한 파일이 없거나 유효한 설치를 확인할 수 없다는 뜻입니다. `profile_unavailable`이면 앱 버전과 전체 모델 목록을 확인하세요.
- `-Compare` 결과에는 항상 네 행이 있습니다. 준비 단계에서 멈추면 기준 행에 `not_run`이 표시됩니다. 기준 구성의 측정 결과가 없으면 나머지 행은 `baseline_required`입니다. 비교 도중 중단하면 이후 행은 `skipped_after_abort`로 표시됩니다.
- `test_blocked`는 전체 메모리가 부족한 경우입니다. `test_deferred`이면 다른 작업을 줄이고 여유 메모리와 CPU 부하가 확인될 때 다시 실행하세요. `insufficient_disk`이면 임시 복사 공간을 확인하세요.
- `verification_failed`, `benchmark_failed`이면 위의 `failure_stage`와 `failure_code` 표를 참고하세요. `timeout`은 측정 명령의 대기 한도(기본 900초)를 넘은 경우입니다. 이전 측정값을 이번 결과로 표시하지 않습니다.
- `invalid_sample`은 측정 결과를 검증할 수 없다는 뜻입니다. 예를 들어 `content_warning`이 `false`인데 `content_issue`에 인식이나 번역 문제가 기록돼 있으면 이 결과를 제외합니다. `invalid_sample`이나 `model_scan_failed`가 나오면 앱 버전과 실행 환경을 확인하세요.

측정 결과에는 실행 파일의 SHA-256과 점검 수치가 포함됩니다. 모델 경로, 원문, 번역문, 원시 오류 문구는 제외합니다. 외부로 전송하지 않습니다. 실제 입력과 긴 회의의 자막 지연은 별도로 확인하세요. 스크립트의 분기와 파일 정리는 PowerShell 7과 모의 앱으로 검사했습니다. Windows 실기에서의 측정은 아직 필요합니다.
