// Editorial copy for the published site. Short control labels shared with
// the interactive player live in labels.mjs.
export const copy = {
  ko: {
    title: 'CueThread — 한국어와 영어를 실시간으로 번역하는 자막 앱',
    description:
      '회의와 영상의 음성을 내 컴퓨터에서 실시간으로 번역합니다. Mac용 0.1.2부터 한국어와 영어 중 번역할 언어를 선택할 수 있습니다.',
    headline: '두 언어로 말해도,<br><em>번역은 한 언어로.</em>',
    intro: '한국어와 영어가 오가는 회의와 영상을<br>내 컴퓨터에서 실시간으로 번역하세요.',
    demoTitle: '어느 언어로<br>번역할까요?',
    demoIntro: '번역할 언어를 바꿔 보세요. 번역문 아래에 원문이 표시되고, 선택한 언어로 한 말은 한 번만 나옵니다.',
    featureTitle: '내 컴퓨터에서 바로 번역',
    features: [
      [
        'shield',
        '인터넷 없이 번역',
        '모델을 설치하면 인터넷 없이도 번역할 수 있습니다. 이때 음성, 자막, 등록한 용어를 외부로 보내지 않습니다.',
      ],
      [
        'mic',
        '화자 구분',
        '화자 구분 모델을 설치하면 목소리별로 자막에 별명과 아이콘을 표시합니다. 짧은 발언은 구분하지 못할 수 있습니다.',
      ],
      [
        'book',
        '용어와 이름',
        '영어 용어나 이름을 원하는 한글 표기와 함께 등록하세요. 한국어로 번역할 때 참고합니다.',
      ],
      [
        'history',
        '문장별 다시 듣기',
        'Mac에서 녹음한 회의의 자막을 누르면 그 문장만 다시 들을 수 있습니다. 시각을 누르면 그 지점부터 이어서 재생합니다.',
      ],
    ],
    filmTitle: '실제 회의에서<br>확인해 보세요.',
    filmIntro: '공개 회의 영상에 영어 원문과 한국어 번역이 표시되는 모습을 실제 속도로 담았습니다.',
    labs: 'ChatGPT를 구독 중이라면 Codex CLI에 로그인해 회의와 영상을 실시간으로 번역하세요. 한국어 또는 영어 번역문과 원문을 함께 볼 수 있습니다.',
    privateBuild: '공개 설치 파일에는 포함되지 않습니다.',
    caption: '다음 회의는 목요일이에요.',
    send: '동의 후 연결되면 선택한 소리(시스템 소리 또는 마이크)를 번역 언어와 함께 OpenAI로 보냅니다.',
    record:
      '시작 전에 ‘이번 번역 녹음’을 끄면 Mac에 녹음 파일을 저장하지 않습니다. <strong>음성 전송은 계속됩니다.</strong>',
    stop: '음성 전송을 멈추고 마지막 번역이 끝나면 Mac에 설치한 모델로 전환합니다.',
    steps: [
      'Mac 개인용 빌드와 Live 실행 환경을 설치하고 앱에서 음성 인식과 번역 모델을 준비하세요.',
      '공식 Codex CLI에 구독 중인 ChatGPT 계정으로 로그인하세요. API 키 없이 구독 한도 내에서 이용합니다.',
      '번역 언어를 고르세요. 시스템 소리와 마이크 중 하나만 켜고, 마이크를 쓰려면 ‘계속 켬’을 선택하세요.',
      '모델 메뉴에서 <b>실험실 → Codex Live</b>를 선택하세요. ‘이번 세션에만 음성 전송 허용’을 누른 뒤 <b>번역 시작</b>을 누르세요.',
    ],
    limits:
      '등록한 용어는 보내지 않습니다. 화자 구분과 ‘누르는 동안만’ 모드는 지원하지 않습니다. 원문과 번역문이 서로 다른 곳에서 끊기거나 말끝이 빠질 수 있습니다.',
    platformNote:
      'Windows와 Ubuntu에서는 Codex Live를 사용할 수 없습니다. 컴퓨터에 설치한 모델로 영어 음성을 한국어로 번역할 수 있습니다.',
    modelsNote: '처음 실행할 때 앱에서 음성 인식 모델과 번역 모델을 내려받으세요.',
    modelsAlt: '추천 모델의 다운로드 용량과 필요한 여유 공간',
    playbackAlt: '재생 중인 문장이 강조된 번역 기록과 재생 버튼',
    questions: [
      [
        '설치하려면 여유 공간이 얼마나 필요한가요?',
        '새 번역에서 추천 구성을 선택하면 다운로드 용량과 필요한 여유 공간이 표시됩니다. 예를 들어 Qwen3-ASR ‘가볍게’ 구성은 Mac에서 약 2.36 GB, Windows와 Ubuntu에서 약 3.23 GB를 내려받습니다. 설치 중에는 추가 공간이 필요합니다.',
        'models',
      ],
      [
        '회의나 영상의 소리를 어떻게 번역하나요?',
        '회의에 참여하거나 영상을 재생하세요. CueThread에서 시스템 소리를 켜고 ‘번역 시작’을 누르세요. 권한 요청이 나타나면 허용하세요. 컴퓨터에 설치한 모델로 번역할 때는 마이크를 함께 켜면 내 목소리도 번역할 수 있습니다.',
      ],
      [
        '인터넷 없이도 쓸 수 있나요?',
        '네. 앱과 모델을 내려받은 뒤에는 인터넷 없이도 음성을 인식하고 번역할 수 있습니다. 실험실의 Codex Live는 인터넷 연결이 필요합니다.',
      ],
      [
        '한국어와 영어가 섞인 회의도 번역할 수 있나요?',
        'Mac용 0.1.2에서는 두 언어를 자동으로 구분합니다. ‘영어로 번역’을 선택하면 한국어 발언은 영어로 번역하고 영어 발언은 그대로 표시합니다. 한 문장에 두 언어가 섞이면 정확도가 낮아질 수 있습니다.',
      ],
      [
        '번역문과 원문을 함께 볼 수 있나요?',
        'Mac용 0.1.2에서는 설정 → 번역 → 번역 표시에서 ‘번역문 + 원문’을 선택하세요. 선택한 언어로 말한 문장은 한 번만 표시됩니다.',
      ],
      [
        '앱 메뉴와 번역 언어를 다르게 설정할 수 있나요?',
        '네. Mac용 0.1.2는 처음 실행할 때 시스템 언어에 따라 번역 언어를 정합니다. 설정 → 일반 → 앱 표시 언어에서 메뉴 언어만 바꿀 수 있습니다.',
      ],
      [
        '녹음과 자막은 어디에 저장되나요?',
        '자막과 녹음은 내 컴퓨터에 저장됩니다. 앱의 ‘번역 기록’에서 확인하세요. 녹음과 문장별 재생은 Mac에서만 지원합니다. 자동 녹음은 기본으로 켜져 있으니 참여자의 동의를 먼저 확인하세요. 자막만 필요하면 시작 전에 ‘이번 번역 녹음’을 끄세요.',
        'playback',
      ],
    ],
  },
  en: {
    title: 'CueThread — Live translation between English and Korean',
    description:
      'Follow meetings and videos with live captions. CueThread translates on your computer by default. Choose English or Korean on Mac starting with version 0.1.2.',
    headline: 'Two languages spoken.<br><em>Translated into one.</em>',
    intro:
      'Follow meetings and videos in English or Korean.<br>CueThread translates speech in real time on your computer.',
    demoTitle: 'Translate to English<br>or Korean?',
    demoIntro:
      'Try switching between English and Korean. The original appears below each translation. Lines already in your chosen language appear only once.',
    featureTitle: 'Translation runs on your computer.',
    features: [
      [
        'shield',
        'Translate offline',
        'Once you’ve installed the models, you can translate offline. Your audio, captions, and glossary stay on your computer.',
      ],
      [
        'mic',
        'Follow each speaker',
        'Install the optional speaker model to see a nickname and icon when the speaker changes. Short replies may go unlabeled.',
      ],
      [
        'book',
        'Terms and names',
        'Add English names and technical terms to your glossary to tell CueThread how to write them in Korean.',
      ],
      [
        'history',
        'Replay a sentence',
        'On Mac, open a recorded meeting and click a caption to replay that sentence. Click its timestamp to keep listening from there.',
      ],
    ],
    filmTitle: 'See it in a<br>real meeting.',
    filmIntro: 'Watch CueThread transcribe a public meeting in English and add Korean captions in real time.',
    labs: 'Use your ChatGPT subscription to translate meetings and videos live. Sign in to Codex CLI to see the original alongside the English or Korean translation.',
    privateBuild: 'Public downloads don’t include Codex Live.',
    caption: 'Our next meeting is on Thursday.',
    send: 'Once you give permission and connect, CueThread sends audio from the selected source (system audio or microphone) and target language to OpenAI.',
    record:
      'Turn off “Record this session” before you start to keep CueThread from saving an audio file on your Mac. <strong>Audio still goes to OpenAI.</strong>',
    stop: 'CueThread stops sending audio, waits for the last translation, then switches back to the models installed on your Mac.',
    steps: [
      'Build CueThread for personal use on your Mac, install the Live runtime, and set up the speech recognition and translation models.',
      'Sign in to the official Codex CLI with the account you use for your ChatGPT subscription. Your plan’s usage limits apply. You don’t need an API key.',
      'Choose a target language and one audio source. Turn on System audio or set Microphone to “Always on.”',
      'In the model menu, select <b>Labs → Codex Live</b>. Click “Allow audio for this session,” then <b>Start translation</b>.',
    ],
    limits:
      'Your glossary stays on your Mac. Codex Live doesn’t support speaker labels or push to talk. The original and translation may break at different points, and the last few words of a sentence may be missing.',
    platformNote:
      'Codex Live isn’t available on Windows or Ubuntu. CueThread uses models installed on your computer to translate spoken English into Korean.',
    modelsNote:
      'The first time you open CueThread, download the speech recognition and translation models in the app.',
    modelsAlt: 'Recommended models, download size, and required disk space in the Korean interface',
    playbackAlt: 'Playback controls and the current caption in a saved session on Mac',
    questions: [
      [
        'How much disk space do I need?',
        'Select New session and choose a preset to see the download size and required disk space. The Light preset with Qwen3-ASR downloads about 2.36 GB on Mac and 3.23 GB on Windows or Ubuntu. Installation requires extra space.',
        'models',
      ],
      [
        'How do I get captions for a meeting or video?',
        'Join the meeting or play the video. In CueThread, turn on System audio and click Start translation. Allow audio access when prompted. When you use the models installed on your computer, you can turn on Microphone at the same time to include your voice.',
      ],
      [
        'Can I use CueThread offline?',
        'Yes. You need an internet connection to download the app and models. After that, speech recognition and translation can run entirely on your computer. Codex Live requires an internet connection.',
      ],
      [
        'What if people switch between English and Korean?',
        'CueThread 0.1.2 for Mac detects both languages automatically. With “Translate to English” selected, it translates Korean speech and transcribes English speech. Accuracy can drop when someone mixes both languages in one sentence.',
      ],
      [
        'Can I see the original and the translation together?',
        'In CueThread 0.1.2 for Mac, go to Settings → Translation → Translation display and select “Translation + original.” Lines already in your chosen language appear only once.',
      ],
      [
        'Can I use one language for menus and another for translations?',
        'Yes. CueThread 0.1.2 for Mac uses your system language to set the initial translation language. You can then change Settings → General → App language without changing your translation language.',
      ],
      [
        'Where are my captions and recordings saved?',
        'Open History to find saved sessions on your computer. Recording and sentence playback are available only on Mac. Recording is on by default. Get everyone’s permission before recording. For captions only, turn off “Record this session” before you start.',
        'playback',
      ],
    ],
  },
}
