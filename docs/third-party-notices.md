# 외부 자료와 라이선스

- macOS 녹음과 재생에 libopus와 Rust의 opus, opusic-sys, ogg를 사용합니다. [라이선스 고지](../support/Opus-LICENSE.txt)
- `support/silero_vad.onnx`는 [Silero VAD](https://github.com/snakers4/silero-vad)의 일부입니다. [MIT 라이선스 원문](../support/Silero-LICENSE.txt)을 확인하세요.
- `ui/speaker-avatars.svg`는 [DiceBear의 Clay](https://www.dicebear.com/styles/clay/)를 사용합니다. [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)이 적용됩니다.
- `support/sample.pcm`과 `docs/pipeline.html`의 내장 WAV는 Vassil Panayotov, Guoguo Chen, Daniel Povey, Sanjeev Khudanpur가 제작한 [LibriSpeech test-clean](https://www.openslr.org/12/)의 발화 `8230-279154-0023`을 사용합니다. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)에 따라 배포됩니다. 원본을 16 kHz 모노 부호 있는 16비트 PCM으로 변환하고 무음을 추가해 6.8초로 맞췄습니다.

별도로 내려받는 모델 가중치와 평가 데이터에는 각각의 라이선스가 적용됩니다. 앱 소스 코드 라이선스는 이 자료에 대한 권리를 부여하지 않습니다.

## Windows 및 Ubuntu 음성 인식

[Qwen3-ASR](https://github.com/QwenLM/Qwen3-ASR)의 일본어 정렬용 모듈은 해당 기능을 호출할 때만 불러오도록 수정했습니다. CueThread는 이 기능을 사용하지 않으며 일본어 정렬 사전은 포함하지 않습니다.

## Windows 실행 환경

- Windows 빌드에는 [Microsoft Edge WebView2 Evergreen 설치 도구](https://developer.microsoft.com/microsoft-edge/webview2/), [.NET Desktop Runtime](https://dotnet.microsoft.com/download/dotnet/10.0), [Visual C++ 재배포 파일](https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files)이 포함됩니다. 각 구성 요소에는 해당 배포자의 라이선스가 적용됩니다.
- [pywebview](https://github.com/r0x0r/pywebview)의 Windows 폴더 선택 코드는 .NET Desktop의 공개 API를 사용하도록 수정했습니다. BSD 3-Clause 라이선스 원문은 배포 폴더의 `resources/runtime/Lib/site-packages/pywebview-6.2.1.dist-info/licenses/LICENSE`에 있습니다.

[whisper.cpp](https://github.com/ggml-org/whisper.cpp) v1.8.3을 음성 인식에 사용합니다. 라이선스 원문은 macOS 앱의 `Contents/Resources/RuntimeLicenses/whisper.cpp.txt`와 다른 플랫폼의 `resources/licenses/whisper.cpp.txt`에 포함합니다. [Whisper 가중치](https://huggingface.co/ggerganov/whisper.cpp)는 모델을 선택할 때 따로 받습니다.

## 회의 영상

README의 GIF와 MP4는 LWyatt (WMF)의 [February 2023 Wikimedia Enterprise API community conversation meeting](https://commons.wikimedia.org/wiki/File:February_2023_Wikimedia_Enterprise_API_community_conversation_meeting.webm)을 발췌해 제작했습니다. 원본과 두 편집본에는 [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)이 적용됩니다.

- 원본에서 세 구간(01:35.50–01:42.35, 02:14.50–02:22.50, 05:06.55–05:10.10)을 골랐습니다. 참가자 이름표를 제외하고 세 화면을 세로로 배치했습니다. 각 발언 뒤에는 마지막 화면과 무음을 잠시 유지했습니다.
- 편집한 음성을 CueThread 0.1.0의 시스템 소리 처리 경로에 원래 속도로 입력했습니다. 앱이 생성한 자막과 화자 정보를 표시 시각에 맞춰 실제 앱 UI에 재생하고 회의 영상과 나란히 배치했습니다. 인식 원문과 번역은 수정하지 않았습니다.
- GIF는 MP4 중 12초를 소리 없이 보여 줍니다. 이 영상은 사용 예시이며 회의 주최자나 참가자가 CueThread를 추천한다는 의미는 없습니다.
