// Shared by desktop captions, the Chrome side panel and the tab overlay.
function createCaptionRenderer(streaming = () => true) {
  const setText = (element, value) => {
    if (element.textContent === value) return;
    if (element.childNodes.length !== 1 || element.firstChild.nodeType !== Node.TEXT_NODE) { element.textContent = value; return; }
    const child = element.firstChild;
    const previous = child.data;
    let start = 0;
    let beforeEnd = previous.length;
    let afterEnd = value.length;
    while (start < beforeEnd && start < afterEnd && previous[start] === value[start]) start++;
    while (beforeEnd > start && afterEnd > start && previous[beforeEnd - 1] === value[afterEnd - 1]) { beforeEnd--; afterEnd--; }
    // Patch only the changed range so a selection in the stable prefix survives streaming growth.
    child.replaceData(start, beforeEnd - start, value.slice(start, afterEnd));
  };

  // Match only the generated vocabulary for this avatar (src/speakers.rs).
  const speakerAdjectives = new Map([
    ['맑은', 'Clear'], ['시원한', 'Cool'], ['화창한', 'Sunny'], ['고요한', 'Quiet'],
    ['청명한', 'Bright'], ['잔잔한', 'Calm'], ['선선한', 'Breezy'], ['포근한', 'Soft'],
    ['은은한', 'Mellow'], ['산뜻한', 'Fresh'], ['평화로운', 'Peaceful'], ['싱그러운', 'Dewy'],
    ['따스한', 'Warm'], ['살랑이는', 'Gentle'], ['아늑한', 'Cozy'], ['상쾌한', 'Crisp']
  ]);
  const speakerSubjects = [
    ['잎새', 'Leaf'], ['블루베리', 'Blueberry'], ['자수정', 'Amethyst'], ['푸딩', 'Pudding'],
    ['솜사탕', 'Cotton Candy'], ['눈사람', 'Snowman'], ['산토끼', 'Hare'], ['선인장', 'Cactus'],
    ['한라봉', 'Tangerine'], ['인절미', 'Rice Cake'], ['완두콩', 'Pea'], ['물방울', 'Droplet']
  ];
  function speakerDisplayName({ name, avatar }) {
    if (document.documentElement.lang !== 'en') return name;
    const subject = speakerSubjects[avatar];
    const space = name.indexOf(' ');
    if (!subject || space < 1 || name.slice(space + 1) !== subject[0]) return name;
    const adjective = speakerAdjectives.get(name.slice(0, space));
    return adjective ? adjective + ' ' + subject[1] : name;
  }

  function makeSpeaker() {
    const speaker = document.createElement('span'); speaker.className = 'speaker-name'; speaker.hidden = true;
    const avatar = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); avatar.setAttribute('viewBox', '0 0 24 24'); avatar.setAttribute('aria-hidden', 'true'); avatar.classList.add('speaker-avatar');
    const avatarIcon = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    avatarIcon.setAttribute('width', '24'); avatarIcon.setAttribute('height', '24');
    avatar.append(avatarIcon);
    return { speaker, avatar, avatarIcon };
  }
  const speakerAvatars = Array.from(document.querySelectorAll('#speaker-avatars symbol'), (symbol) => '#' + symbol.id);
  function speakerValue(value) {
    if (!value || typeof value !== 'object' || typeof value.id !== 'string' || !value.id.trim()
      || typeof value.name !== 'string' || !value.name.trim()) return null;
    return {
      id: value.id, name: value.name,
      avatar: Number.isInteger(value.avatar) && value.avatar >= 0 && value.avatar < speakerAvatars.length ? value.avatar : 0,
      color: Number.isInteger(value.color) && value.color >= 0 && value.color < 8 ? value.color : 0
    };
  }
  function updateSpeaker(node, speaker, localeChanged) {
    const previous = node.speakerValue;
    const sameSpeaker = previous === speaker || (previous && speaker && previous.id === speaker.id
      && previous.name === speaker.name && previous.avatar === speaker.avatar && previous.color === speaker.color);
    if (sameSpeaker && (!speaker || !localeChanged)) return false;
    node.speakerValue = speaker;
    node.speaker.hidden = !speaker;
    node.article.dataset.speakerId = speaker ? speaker.id : '';
    if (!speaker) { node.article.style.removeProperty('--voice'); return true; }
    node.article.style.setProperty('--voice', 'var(--speaker-' + speaker.color + ')');
    const name = speakerDisplayName(speaker);
    setText(node.speaker, name);
    node.speaker.title = name;
    node.speaker.setAttribute('aria-label', (document.documentElement.lang === 'en' ? 'Speaker ' : '화자 ') + name);
    if (speakerAvatars[speaker.avatar]) node.avatarIcon.setAttribute('href', speakerAvatars[speaker.avatar]);
    return true;
  }

  function translationChanges(previous, next) {
    // Keep words, Hangul, numbers and punctuation intact; whitespace is never emphasized.
    const tokenize = (value) => value.match(/\s+|[\p{L}\p{M}]+|\p{N}+(?:[.,]\p{N}+)*|[^\s\p{L}\p{M}\p{N}]+/gu) || [];
    const before = tokenize(previous);
    const after = tokenize(next);
    const changed = after.map(() => true);
    let start = 0;
    let beforeEnd = before.length;
    let afterEnd = after.length;
    while (start < beforeEnd && start < afterEnd && before[start] === after[start]) changed[start++] = false;
    while (beforeEnd > start && afterEnd > start && before[beforeEnd - 1] === after[afterEnd - 1]) {
      changed[--afterEnd] = false;
      beforeEnd--;
    }
    const rows = beforeEnd - start;
    const columns = afterEnd - start;
    // Captions are short. Bound the matrix for unusually long input, retaining the common edges.
    if (rows && columns && (rows + 1) * (columns + 1) <= 65536) {
      const width = columns + 1;
      const lengths = new Uint16Array((rows + 1) * width);
      for (let i = rows - 1; i >= 0; i--) {
        for (let j = columns - 1; j >= 0; j--) {
          lengths[i * width + j] = before[start + i] === after[start + j]
            ? 1 + lengths[(i + 1) * width + j + 1]
            : Math.max(lengths[(i + 1) * width + j], lengths[i * width + j + 1]);
        }
      }
      let i = 0;
      let j = 0;
      while (i < rows && j < columns) {
        if (before[start + i] === after[start + j]) { changed[start + j] = false; i++; j++; }
        else if (lengths[(i + 1) * width + j] >= lengths[i * width + j + 1]) i++;
        else j++;
      }
    } else if (rows && columns) {
      // For oversized revisions, conservatively match shared tokens in linear space.
      const remaining = new Map();
      for (let i = start; i < beforeEnd; i++) remaining.set(before[i], (remaining.get(before[i]) || 0) + 1);
      for (let j = start; j < afterEnd; j++) {
        const count = remaining.get(after[j]) || 0;
        if (count) { changed[j] = false; remaining.set(after[j], count - 1); }
      }
    }
    const parts = [];
    after.forEach((value, index) => {
      const highlight = changed[index] && /\S/u.test(value);
      const last = parts[parts.length - 1];
      if (last && last.changed === highlight) last.text += value;
      else parts.push({ text: value, changed: highlight });
    });
    return parts;
  }
  function clearCaptionHighlight(node) {
    if (node.highlightTimer !== null) { clearTimeout(node.highlightTimer); node.highlightTimer = null; }
    node.translation.querySelectorAll('.caption-change').forEach((part) => part.classList.remove('caption-change'));
  }
  function translationState(node, next, clear, moved) {
    // Hold the last legible draft through a retry, never through a withdrawal.
    const previous = node.translationText;
    const text = next || (clear || moved ? '' : previous);
    const reflow = streaming() && (moved || (previous.length > text.length && previous.startsWith(text)));
    return { text, reflow };
  }
  function updateTranslation(node, translated, fallback, reflow) {
    const value = translated || fallback;
    if (node.translationText === translated && node.translationValue === value) {
      if (reflow) clearCaptionHighlight(node);
      return;
    }
    const previous = node.translationText;
    node.translationText = translated;
    node.translationValue = value;
    if (!reflow && previous && streaming() && translated.startsWith(previous)) {
      // Preserve the highlight timer while new words arrive after a correction.
      if (node.highlightTimer === null) setText(node.translation, value);
      else node.translation.append(document.createTextNode(translated.slice(previous.length)));
      return;
    }
    clearCaptionHighlight(node);
    if (!previous || !translated || reflow) { setText(node.translation, value); return; }
    // Completing a withheld phrase adds words without correcting the prefix.
    const opening = previous.replace(/(?:…|\.{3})$/u, '').trimEnd();
    if (opening && opening !== previous && translated.startsWith(opening)) {
      setText(node.translation, value);
      return;
    }
    const fragment = document.createDocumentFragment();
    let highlighted = false;
    for (const part of translationChanges(previous, translated)) {
      if (!part.changed) fragment.append(document.createTextNode(part.text));
      else {
        const span = document.createElement('span'); span.className = 'caption-piece caption-change'; span.textContent = part.text;
        fragment.append(span); highlighted = true;
      }
    }
    node.translation.replaceChildren(fragment);
    if (highlighted) node.highlightTimer = setTimeout(() => clearCaptionHighlight(node), 3000);
  }

  return {
    setText, speakerAvatars, speakerValue, speakerDisplayName, makeSpeaker, updateSpeaker,
    clearCaptionHighlight, translationState, updateTranslation
  };
}
