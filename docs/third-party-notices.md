# 외부 자료와 라이선스

- macOS 녹음과 재생에 libopus와 Rust의 opus, opusic-sys, ogg를 사용합니다. [라이선스 고지](../support/Opus-LICENSE.txt)
- `support/silero_vad.onnx`는 [Silero VAD](https://github.com/snakers4/silero-vad)의 일부입니다. [MIT 라이선스 원문](../support/Silero-LICENSE.txt)을 확인하세요.
- `ui/speaker-avatars.svg`는 [DiceBear의 Clay](https://www.dicebear.com/styles/clay/)를 사용합니다. [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)이 적용됩니다.
- `support/sample.pcm`과 `docs/pipeline.html`의 내장 WAV는 Vassil Panayotov, Guoguo Chen, Daniel Povey, Sanjeev Khudanpur가 제작한 [LibriSpeech test-clean](https://www.openslr.org/12/)의 발화 `8230-279154-0023`을 사용합니다. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)에 따라 배포됩니다. 원본을 16 kHz 모노 부호 있는 16비트 PCM으로 변환하고 무음을 추가해 6.8초로 맞췄습니다.

별도로 내려받는 모델 가중치와 평가 데이터에는 각각의 라이선스가 적용됩니다. 앱 소스 코드 라이선스는 이 자료에 대한 권리를 부여하지 않습니다.
