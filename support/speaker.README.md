# 로컬 화자 특징 추출

`src/speaker_engine.rs`는 화자 구분 세션마다 별도의 Python 작업 프로세스를 실행합니다. 이 프로세스는 WeSpeaker VoxCeleb ResNet34 화자 검증 모델로 256차원 특징 벡터를 추출합니다. Rust 세션에서 L2 정규화와 화자 일치 판정을 담당합니다. 입력 형식은 16 kHz 모노 부호 있는 16비트 리틀 엔디언 PCM입니다. 작업 프로세스는 음성과 전사를 실행 인자로 전달하거나 업로드·기록·저장하지 않습니다. 추론 코드에 네트워크 기능은 없습니다.

## 설치

설정의 화자 구분 설치 버튼을 사용합니다. 번들 인터프리터는 화자 추론용 패키지를 별도로 사용합니다. `LocalModels/components/speaker`에 정상 모델이 있으면 우선 사용하고, 없으면 읽기 전용인 기존 `SpeakerModels` 설치본을 확인합니다. 기존 `speaker_install.py`는 개발자용 패키징 도구입니다.

## 배포 파일과 출처

sherpa-onnx [공식 화자 모델 배포판](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models)의 `wespeaker_en_voxceleb_resnet34.onnx` 파일은 26,534,404바이트입니다. 아래 값으로 SHA-256을 확인합니다.

```text
6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8
```

이 해시는 2026년 12월 7일에 전체 평균을 이용한 특징 정규화가 수정된 버전에 해당합니다. 이전 버전에서 서로 다른 화자 사이의 유사도가 높았던 문제는 [원본 프로젝트의 수정 기록](https://github.com/k2-fsa/sherpa-onnx/issues/4405)에서 확인할 수 있습니다. 작업 프로세스는 모델을 로드할 때마다 전체 파일의 SHA-256을 확인합니다. 이전 모델로 대체하거나 해시가 다른 모델 사이에서 화자 중심 벡터를 재사용하지 마세요.

`speaker-requirements.txt`에 Apple Silicon용 공식 휠과 SHA-256을 고정했습니다. 설치 시 해시를 검증하고 바이너리 휠만 사용합니다. 추가 의존성 탐색과 소스 빌드는 수행하지 않습니다. 배포 정보는 [sherpa-onnx 2.0.4](https://pypi.org/pypi/sherpa-onnx/2.0.4/json), [sherpa-onnx-core 2.0.4](https://pypi.org/pypi/sherpa-onnx-core/2.0.4/json), [NumPy 2.4.6](https://pypi.org/pypi/numpy/2.4.6/json)에 있습니다.

WeSpeaker 팀이 VoxCeleb으로 학습한 모델을 sherpa-onnx용으로 변환했습니다. WeSpeaker의 [모델 라이선스 안내](https://github.com/wenet-e2e/wespeaker/blob/9ce7995648a281ba6ce6f4e7a33941672ef22779/docs/pretrained.md#model-license)는 VoxCeleb 사전 학습 가중치에 CC BY 4.0을 명시합니다. sherpa-onnx 코드는 Apache 2.0, NumPy는 BSD 라이선스를 따릅니다. 설치된 휠의 메타데이터에 라이선스 원문이 포함됩니다.

## 실행 규약과 제한

백그라운드 작업에서 `SpeakerEngine::open()`을 한 번 호출합니다. 세션 동안 `embed(&mut self, pcm: &[i16]) -> Result<Vec<f32>, String>`을 재사용하고 종료 시 해제합니다. 사용 가능한 입력은 0.9~12초입니다.

- 짧거나 조용하거나 신호가 약해 판정할 수 없으면 `Ok(Vec::new())`를 반환합니다. 이때 화자 배정을 보류하고 런타임은 유지합니다.
- `Err`는 모델, 런타임 또는 통신 규약의 오류를 뜻합니다.

CPU에서 추론 스레드와 수치 연산 스레드를 각각 하나로 제한합니다. 프로세스 우선순위를 낮추고 1초마다 부모 프로세스가 살아 있는지만 확인합니다. PCM 요청과 응답 크기에 상한을 두며 요청 ID가 일치해야 합니다. 로딩은 25초, 추론은 5초로 제한합니다. 제한을 넘기거나 응답 형식이 잘못되면 해당 작업 프로세스를 다시 사용하지 않습니다. Drop이 종료와 회수를 담당합니다. 네이티브 추론 도중 앱이 종료되면 감시 코드도 종료를 처리합니다. 작업 프로세스의 코어 덤프는 비활성화합니다.

## 검증 방법

```sh
cargo test --locked speaker_engine::tests -- --include-ignored
/opt/homebrew/bin/python3.12 -I support/speaker_check.py
/opt/homebrew/bin/python3.12 -I support/speaker_check.py --seconds 4
```

Python 검사는 공식 화자 모델 배포판에서 해시를 고정한 공개 WAV 14개를 메모리로 내려받습니다. 실제 화자 세 명의 기준 음성 7개와 별도 검증 음성 7개를 사용합니다. 화자 후보 순위, 동일·상이 화자 간 코사인 유사도 범위, 벡터의 유한성, 반복 추론의 일관성과 입력 거부 후 모델 재사용을 확인합니다. 마이크를 녹음하거나 음성을 재생하지 않습니다.

기본 실행에서 제외된 Rust 검사는 메모리의 합성음을 사용해 설치된 런타임과 프로세스 간 통신을 확인합니다. 화자 구분 성능은 공개 발화로 검사합니다.
