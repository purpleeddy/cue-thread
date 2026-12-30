# 모델 원본 변경 확인

개발자가 배포처의 공개 메타데이터를 읽어 검토할 변경점을 찾는다. 결과를 JSON 보고서로 남긴다. 앱, 설치 목록, 추천 순위, 배포 피드에는 아무것도 쓰지 않는다. 모델을 추가하기 전에는 [모델 검증 절차](MODEL_LAB.md)를 별도로 거친다.

## 실행

저장소 루트에서 실행한다. `--output`을 생략하면 표준 출력으로 JSON을 보낸다. 파일을 지정하면 상위 폴더가 있어야 하며 기존 파일을 덮어쓰지 않는다.

```sh
python3 -m tools.model_lab.discovery --output "model-scan-$(date -u +%Y%m%dT%H%M%SZ).json"
python3 -m tools.model_lab.discovery --repo ggerganov/whisper.cpp
mkdir -p .local/model-lab/discovery
python3 -B -m tools.model_lab.discovery --daily .local/model-lab/discovery
python3 -m unittest discover -s tests -p test_model_discovery.py
```

`--daily`는 명령을 실행한 UTC 날짜별로 한 번 조회한다. 해당 폴더에 같은 날짜의 보고서가 있으면 오류가 포함된 경우에도 그 요약과 종료 상태를 되돌려 준다. 당일 재검사가 필요하면 `--output`에 다른 경로를 지정한다. 이 명령은 예약 작업을 설치하지 않는다. [앱용 서명 목록](MODEL_REGISTRY.md#선택적-목록-업데이트)과 저장 위치 및 용도가 다르다.

`--repo`는 목록에 등록된 저장소 한 곳의 모든 버전을 대조한다. 다른 저장소와 새 계열을 검색하지 않는다. 전체 조회와 섞이지 않도록 `--daily`와 함께 쓸 수 없다. 여러 원본이 한꺼번에 바뀌면 최신 정보부터 읽는다. 요청 한도 때문에 이전 버전을 확인하지 못한 원본은 `lookup_limit`으로 남기며 `--repo`로 해당 원본을 다시 확인할 수 있다.

종료 코드 `0`은 조회 완료를 뜻한다. 변경이나 미확인 항목이 있어도 조회가 끝났으면 성공이다. `1`이면 일부 조회에 실패했으므로 보고서의 `errors`를 확인한다. `2`이면 명령 인수, 로컬 기준값 또는 출력 경로를 확인한다. 단위 테스트는 네트워크를 쓰지 않는다.

## 확인 범위

- [기본 목록](../../support/catalog.json), [Windows·Ubuntu 목록](../../support/portable_catalog.json), [연구용 목록](../../tools/model_lab/pool.json)의 원본을 저장소와 버전별로 묶는다. 같은 원본의 최신 버전은 한 번만 조회한다. [Hugging Face Hub API](https://huggingface.co/docs/hub/en/api)에서 커밋, 라이선스, 접근 승인 조건, 파일 이름, 크기, LFS SHA-256을 읽는다. 최신 커밋이 달라졌을 때만 고정한 커밋도 조회한다.
- [관찰 목록](../../tools/model_lab/watch.json)은 [Cohere Transcribe 2.0 Nano](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano), MLX Qwen3-ASR 5·6비트, [TranslateGemma 4B](https://huggingface.co/google/translategemma-4b-it), [Gaon](https://huggingface.co/k08200/gaon-1.7b-v2-translate), [VoxNexus MT](https://huggingface.co/voxnexusai/VoxNexus-MT-0.6B-GGUF), [Singlate](https://huggingface.co/Singlate/Singlate-Realtime-Translate-KoEn-1.7B)를 포함한다. 새 저장소 검색은 지정한 게시자와 이름 접두사 조합으로 제한한다. 결과에 나온 새 저장소는 이름만 기록한다.
- [GitHub 릴리스 API](https://docs.github.com/en/rest/releases/releases#get-a-release-by-tag-name)에서 Sherpa-ONNX의 [음성 인식](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models)과 [화자 구분](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models) 태그만 확인한다. Cohere와 [Nemotron](../../tools/nemotron/prepare.py)은 압축 파일 기준으로 비교한다. 화자 모델은 설치용 ResNet34와 관찰 중인 CAM++ 두 종류, ResNet LM 네 종류, TitaNet과 공개 체크섬 파일을 확인한다.

HTTPS로 `huggingface.co`와 `api.github.com`만 호출한다. 실행당 최대 64회, 동시 4회, 소켓 대기 8초, 응답당 2 MiB로 제한한다. 리디렉션과 응답의 다운로드 주소를 따라가지 않으며 가중치, 인증 키, 사용자 녹음이나 설치 정보를 읽지 않는다.

2026-12-25 UTC에 게시자와 접두사 8쌍을 검색했다. Gaon 계열에서 새 저장소 네 개를 찾았다. 이 중 한영 번역용 GGUF는 원본과 별개로 버전과 파일 해시를 고정했다. [Hy-MT3 1.8B i1 변환본](https://huggingface.co/mradermacher/Hy-MT3-1.8B-i1-GGUF) 네 파일은 Tencent가 제공하는 두 파일과 별도로 추적한다. 2026-12-26 UTC 재조회에는 30개 원본의 파일 150개가 포함됐다. 비교 가능한 항목에서 변경과 조회 실패는 없었고 21개 원본에 미확인 항목이 남았다. 예를 들어 Gaon 원본은 라이선스가 명시돼 있지만 GGUF 저장소에는 표시가 없다. VoxNexus는 접근 승인이 필요하고 Singlate는 비상업적 이용 조건이 있어 두 모델 모두 공개 정보만 비교했다.

## 보고서 읽기

먼저 `summary`와 `errors`를 확인하고 `sources`에서 해당 저장소의 `changes`, `files`, `unverified`를 함께 본다. `release`는 항상 `false`다.

| 항목 | 해석 |
|---|---|
| `changed` | 파일 해시·크기, 파일 누락, 라이선스, 접근 조건 또는 새 파일에 차이가 있다. `binary_sha256`과 `binary_size`는 모델 파일의 변화를 뜻한다. |
| `revision_only` | 커밋이 바뀌었지만 비교 대상 파일과 사용 조건에서 차이를 찾지 못했다. 문서만 고쳤을 때도 여기에 해당한다. |
| `revision_unverified` | 커밋은 바뀌었으나 이전 메타데이터나 비교할 값이 부족하다. |
| `unchanged` | 비교 가능한 항목에서 차이를 찾지 못했다. 미확인 항목은 따로 남긴다. |
| `error` | 최신 메타데이터를 가져오지 못했다. 이전 커밋 조회만 실패한 경우에는 최신 결과를 보존한다. |
| `added_variants` | 기존 목록에 없는 저장소, 고정 버전 이후 추가된 모델 파일 또는 지정한 접두사에 맞는 새 릴리스 파일이다. |

`summary.unverified`는 미확인 항목이 하나라도 있는 원본 수다. `sha256`은 배포처의 해시가 없고 `unpinned_size`는 로컬에 개별 파일 크기 기준이 없다는 뜻이다. 여러 파일의 크기 합계가 고정된 경우에는 합계도 검사한다. 작은 파일의 Git 객체 ID는 커밋 간 차이만 확인하는 데 쓴다. 압축 내부 파일, 로컬에서 변환한 CT2·GGUF, 릴리스별 모델 라이선스는 공개 메타데이터만으로 검증할 수 없다. 보고서를 검토한 뒤 기준을 바꿀 때는 원본 버전과 파일 무결성을 별도로 확인한다.
