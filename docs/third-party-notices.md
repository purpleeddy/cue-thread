# 외부 자료와 라이선스

- macOS 녹음과 재생에 libopus와 Rust의 opus, opusic-sys, ogg를 사용합니다. [라이선스 고지](../support/Opus-LICENSE.txt)
- `support/silero_vad.onnx`는 [Silero VAD](https://github.com/snakers4/silero-vad)의 일부입니다. [MIT 라이선스 원문](../support/Silero-LICENSE.txt)을 확인하세요.
- `ui/speaker-avatars.svg`는 [DiceBear의 Clay](https://www.dicebear.com/styles/clay/)를 사용합니다. [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)이 적용됩니다.
- `support/sample.pcm`과 `docs/pipeline.html`의 내장 WAV는 Vassil Panayotov, Guoguo Chen, Daniel Povey, Sanjeev Khudanpur가 제작한 [LibriSpeech test-clean](https://www.openslr.org/12/)의 발화 `8230-279154-0023`을 사용합니다. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)에 따라 배포됩니다. 원본을 16 kHz 모노 부호 있는 16비트 PCM으로 변환하고 무음을 추가해 6.8초로 맞췄습니다.
- 성능 검사에 Google의 [FLEURS](https://huggingface.co/datasets/google/fleurs/tree/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data) 음성 세 개를 사용합니다. 영어 개발 세트의 `11150113890463037787.wav`를 `sample-en-2.pcm`으로, 한국어 테스트 세트의 `375683238417481119.wav`와 `14980373215145777914.wav`를 각각 `sample-ko-1.pcm`, `sample-ko-2.pcm`으로 변환했습니다. 첫 번째 영어 추가 음성과 첫 번째 한국어 음성은 작은 녹음 음량을 보정했습니다. 모두 16 kHz 모노 부호 있는 16비트 PCM이며 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)에 따라 배포합니다.

별도로 내려받는 모델 가중치와 평가 데이터에는 각각의 라이선스가 적용됩니다. 앱 소스 코드 라이선스는 이 자료에 대한 권리를 부여하지 않습니다.

## 앱에 포함된 네이티브 구성 요소

아래 라이선스 원문은 macOS 앱의 `Contents/Resources/RuntimeLicenses`와 Windows·Ubuntu 배포 폴더의 `resources/licenses`에 있습니다. MLX 관련 파일은 macOS에만 들어갑니다. [빌드 도구](../crates/native-build/src/assets.rs)에서 배포 파일의 출처와 SHA-256을 확인할 수 있습니다.

| 용도 | 구성 요소와 라이선스 | 배포 폴더 안의 고지 |
|---|---|---|
| Hy-MT3 번역 서버 | [llama.cpp 1579b02](https://github.com/ggml-org/llama.cpp/blob/1579b02545274244eb159d204218d8dfab37baf0/LICENSE) · MIT | `llama.cpp.txt`와 `llama.cpp/` 아래의 JSON for Modern C++, cpp-httplib, SHA-256, xxHash 고지 |
| Whisper 음성 인식 | [whisper.cpp 1.8.3](https://github.com/ggml-org/whisper.cpp/blob/v1.8.3/LICENSE) · MIT | `whisper.cpp.txt` |
| Apple Silicon의 Qwen3-ASR 연산 | [MLX 0.31.2](https://github.com/ml-explore/mlx/blob/v0.31.2/LICENSE)와 [MLX-C 0.6.0](https://github.com/ml-explore/mlx-c/blob/v0.6.0/LICENSE) · MIT, metal-cpp · Apache 2.0 | `mlx.txt`, `mlx-c.txt`, `metal-cpp.txt` |
| 화자 구분과 음성 감지 | [sherpa-onnx 2.0.4](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/LICENSE) · Apache 2.0 | `sherpa-onnx-2.0.4.txt` |
| ONNX 추론 | [ONNX Runtime 1.28.2](https://github.com/microsoft/onnxruntime/blob/v1.28.2/LICENSE) · MIT | `onnxruntime-1.28.2.txt`, `onnxruntime-1.28.2-ThirdPartyNotices.txt` |

## Rust 라이브러리와 시스템 구성 요소

- [Qwen3-ASR 공통 처리](../crates/qwen-core/Cargo.toml)에 [RustFFT](https://github.com/ejmahler/RustFFT)와 [safetensors](https://github.com/huggingface/safetensors)를 사용합니다. [Windows·Ubuntu CPU 연산](../crates/qwen-cpu/Cargo.toml)에는 [RTen](https://github.com/robertknight/rten)과 [Rayon](https://github.com/rayon-rs/rayon)을 사용합니다. safetensors에는 Apache 2.0, 나머지 세 프로젝트에는 MIT 또는 Apache 2.0이 적용됩니다.
- [모델 설치기](../crates/model-store/Cargo.toml)는 [ureq](https://github.com/algesten/ureq), [rustls](https://github.com/rustls/rustls)와 [webpki-roots](https://github.com/rustls/webpki-roots)의 루트 인증서 목록을 사용합니다. 모델 파일의 SHA-256 검사에는 rustls가 쓰는 [ring](https://github.com/briansmith/ring)을 함께 사용합니다. ring에는 Apache 2.0과 ISC가 함께 적용됩니다. 의존성 버전은 [Cargo.lock](../Cargo.lock)에 고정합니다. 패키지별 라이선스는 `cargo metadata --locked --format-version 1`의 `license`와 `license_file`에서 확인할 수 있습니다.
- Windows 설치형 EXE와 포터블 ZIP에는 [Microsoft Edge WebView2 Evergreen 설치 도구](https://developer.microsoft.com/microsoft-edge/webview2/)와 [Visual C++ 재배포 파일](https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files)이 포함됩니다. 앱은 시스템의 WebView2를 이용합니다. 각 구성 요소에는 Microsoft의 라이선스가 적용됩니다.
- Ubuntu 앱은 시스템에 설치된 GTK 3, WebKitGTK, PulseAudio 라이브러리를 사용합니다. [DEB 의존성 목록](../support/package-linux.sh)과 [Rust 바인딩](../crates/desktop/Cargo.toml)을 참고하세요.

## 별도로 받는 모델

- 음성 인식에는 [Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR)의 [0.6B](https://huggingface.co/Qwen/Qwen3-ASR-0.6B)·[1.7B](https://huggingface.co/Qwen/Qwen3-ASR-1.7B) 또는 [Whisper 가중치](https://huggingface.co/ggerganov/whisper.cpp)를 사용합니다. macOS용 Qwen3-ASR은 [mlx-community](https://huggingface.co/mlx-community)가 변환한 양자화 가중치를 사용합니다.
- 한국어 번역에는 Tencent의 [Hy-MT3 1.8B](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF)와 [Hy-MT3 7B](https://huggingface.co/tencent/Hy-MT3-7B-GGUF)를 사용합니다.
- 화자 구분에는 [WeSpeaker가 VoxCeleb으로 학습한 ResNet34](https://github.com/wenet-e2e/wespeaker/blob/9ce7995648a281ba6ce6f4e7a33941672ef22779/docs/pretrained.md#model-license)의 ONNX 변환본을 사용합니다. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)이 적용됩니다. [배포처와 파일 해시](../support/speaker.README.md#배포-파일과-출처)를 확인하세요.

## 회의 영상

README의 GIF와 MP4는 LWyatt (WMF)의 [February 2023 Wikimedia Enterprise API community conversation meeting](https://commons.wikimedia.org/wiki/File:February_2023_Wikimedia_Enterprise_API_community_conversation_meeting.webm)을 발췌해 제작했습니다. 원본과 두 편집본에는 [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)이 적용됩니다.

- 원본에서 세 구간(01:35.50–01:42.35, 02:14.50–02:22.50, 05:06.55–05:10.10)을 골랐습니다. 참가자 이름표를 제외하고 세 화면을 세로로 배치했습니다. 각 발언 뒤에는 마지막 화면과 무음을 잠시 유지했습니다.
- 편집한 음성을 CueThread 0.1.0의 시스템 소리 처리 경로에 원래 속도로 입력했습니다. 앱이 생성한 자막과 화자 정보를 표시 시각에 맞춰 실제 앱 UI에 재생하고 회의 영상과 나란히 배치했습니다. 인식 원문과 번역은 수정하지 않았습니다.
- GIF는 MP4 중 12초를 소리 없이 보여 줍니다. 이 영상은 사용 예시이며 회의 주최자나 참가자가 CueThread를 추천한다는 의미는 없습니다.
