'use strict';

const captions = createCaptionRenderer();

function makeLine(article, translation, labels, meta = labels) {
  const { speaker, avatar, avatarIcon } = captions.makeSpeaker();
  article.dataset.speakerId = '';
  const legacy = document.createElement('span');
  legacy.hidden = true;
  labels.prepend(legacy, speaker);
  meta.prepend(avatar);
  return {
    article, speaker, avatarIcon, legacy, speakerValue: null, translation,
    translationText: '', translationValue: '', highlightTimer: null
  };
}

function labelLine(line, data) {
  const speaker = captions.speakerValue(data.speaker_profile);
  const locale = document.documentElement.lang;
  captions.updateSpeaker(line, speaker, line.locale !== locale);
  line.locale = locale;
  // Older hosts expose only a display name. Never infer an identity from it.
  const name = speaker ? '' : data.speaker === 'Mic' && locale === 'ko' ? '마이크' : data.speaker || '';
  line.legacy.hidden = !name;
  captions.setText(line.legacy, name);
}

function renderLine(line, data, fallback = '') {
  const previous = line.data;
  const moved = previous && (previous.id !== data.id || previous.start_ms !== data.start_ms);
  const target = data.target_text?.trim() || '';
  const { text, reflow } = captions.translationState(line, target, data.clear_translation || data.final, moved);
  captions.updateTranslation(line, text, fallback, reflow);
  labelLine(line, data);
  line.data = data;
}
