# Nemotron 3.5 스트리밍 음성 인식 실험

[다국어 0.6B 모델](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b)의
[2026년 6월 11일 int8 변환본](https://k2-fsa.github.io/sherpa/onnx/nemo/nemotron-streaming.html)을
로컬에서 비교합니다. NVIDIA 모델 카드에는 OpenMDW-1.1 라이선스가 명시되어 있습니다.
앱의 설치 목록, 기본 선택과 배포 파일에는 모델을 추가하지 않습니다.

## 준비

실험용 어댑터는 Cargo의 `model-lab` 기능을 켠 빌드에만 포함됩니다. macOS에서는
`CUETHREAD_APP_OUTPUT="$PWD/.local/lab.app" bash support/build-app.sh --features model-lab`으로 별도 빌드를 만드세요.


저장소 루트에서 Python 3.11 이상과 curl로 원하는 청크 크기만 준비합니다.
한 번에 약 475 MB를 다운로드하며 압축을 푼 모델은 약 682 MB입니다.

```sh
python3 tools/nemotron/prepare.py 560
python3 tools/nemotron/prepare.py 160
```

위 명령만 네트워크를 사용합니다. 오프라인에서는 미리 받은 공식 압축 파일을
`.local/model-lab/nemotron/560.tar.bz2` 또는 `160.tar.bz2`로 두면 됩니다.
압축 파일 크기와 SHA-256을 확인하고 정해진 파일 네 개만 같은 위치의
`560ms/` 또는 `160ms/` 폴더에 씁니다. 기존 폴더를 덮어쓰지 않습니다.

## 실행

기존 평가 명령의 `--qwen-model`에 준비된 디렉터리의 절대 경로를 지정합니다.
예를 들어 [회의 평가](../../docs/design/MEETING_QUALITY.md)에서 아래 옵션을 사용합니다.

```sh
--qwen-model "$PWD/.local/model-lab/nemotron/560ms" --recognition auto
```

`--recognition en`과 `--recognition ko`로 입력 언어를 고정할 수도 있습니다.
작업 프로세스가 모델 파일 네 개의 크기와 SHA-256을 확인하고 앱에 포함된
[sherpa-onnx 2.0.4 C API](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/sherpa-onnx/c-api/c-api.h)를
사용합니다. CPU 스레드 한 개로 같은 모델의 두 입력 상태를 따로 관리합니다.
그리디 디코딩에서는 어휘 목록과 이전 발화 문맥을 사용하지 않습니다.
경과 시간 비교에는 릴리스 빌드를 사용하세요. 디버그 빌드에서는 특히 초기 해시 검증이 느립니다.

## 두 입력 동시 확인

런타임이 포함된 로컬 실행 파일과 [회의 평가용 음성](../../tests/bilingual_meeting.py)을
준비한 뒤 아래 명령으로 독립적인 채널, 취소, 빈 마지막 패킷 처리를 확인합니다.
앱을 설치하거나 사용자 모델 선택을 바꿀 필요가 없습니다.

```sh
python3 tools/nemotron/smoke.py "$APP" "$PWD/.local/model-lab/nemotron/560ms" \
  "$FRESH/01.wav" "$IT/TkYm33_9ZoQ.wav"
```

스크립트는 16 kHz 모노 PCM16 전체의 해시를 확인한 뒤 각 녹음의 첫 12초를
200 ms씩 번갈아 입력합니다. 출력에는 실제 전사문과 지정어 일치 여부가 포함됩니다.
영어는 첫 번째 검사어만, 한국어는 두 검사어를 확인합니다.
`first_audio_ms`는 첫 글자가 나온 시점까지 입력한 음성 길이로, 앞부분의 무음을 포함합니다.
`rtf`는 준비 시간을 제외한 처리 시간을 총 24초로 나눈 값입니다.
음성을 실시간 속도로 재생하거나 번역과 화면 표시 지연을 측정하지 않습니다.
두 녹음의 지정어 검사만으로 전체 정확도나 추천 모델을 결정할 수 없습니다.
