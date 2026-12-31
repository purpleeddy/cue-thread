import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { rules } from '../../extension/audio/core.js';
import { stream, translateChecked } from '../../extension/audio/pipeline.js';
import { modelFor, prepare } from '../../extension/asr/index.js';
import { languageEvidence, separateLanguages, soundCue, speechText, uncertainDraft } from '../../extension/asr/language.js';
import { trackSpeakers } from '../../extension/speaker/index.js';

const wasm = new WebAssembly.Module(readFileSync(new URL('../../extension/audio/core.wasm', import.meta.url)));
const core = target => rules(new WebAssembly.Instance(wasm).exports, target);

test('a sound cue by itself is never a subtitle or a language hint', () => {
  for (const text of ['(laughing)', '[음악]', '*clears throat*', '*Sighs*', '♪ ♫',
    '(upbeat music) (laughing.)', '[음악]（박수）']) assert.ok(soundCue(text));
  for (const text of ['Music', 'He clears his throat.', '*music* Hello', '♪ 노래', '*restart*',
    '[음악] 안녕하세요. (박수)', '(laughter) Thank you.']) assert.ok(!soundCue(text));
});

test('an uncertain music draft stays hidden past three seconds without filtering spoken words', () => {
  const reading = (languageProb, avgLogprob, noSpeechProb) => ({
    languageProb, result: 'Thank you.', segments: [{avgLogprob, noSpeechProb}]
  });
  assert.ok(uncertainDraft(reading(0.31, -1.22, 0.45), false, 160000));
  assert.ok(uncertainDraft(reading(0.72, -2.8, 0.27), false, 80000));
  assert.ok(uncertainDraft(reading(0.83, -1.54, 0.11), false, 49920));
  assert.ok(!uncertainDraft(reading(0.83, -0.21, 0.11), false, 49920));
  const sentence = { ...reading(0.88, -1.2, 0.04), result:'Thank you for joining us today.' };
  assert.ok(!uncertainDraft(sentence, false, 108800));
  assert.ok(!uncertainDraft(reading(0.96, -0.3, 0.04), false, 18000));
  assert.ok(!uncertainDraft(reading(0.42, -0.5, 0.08), false, 80000));
  assert.ok(!uncertainDraft(reading(0, -0.2, 0.18), true, 80000));
});

test('Whisper silence markers do not erase adjacent speech or literal identifiers', () => {
  assert.equal(speechText(' [BLANK_AUDIO.] '), '');
  assert.equal(speechText('First. [BLANK_AUDIO] Second. [BLANK_AUDIO.]'), 'First. Second.');
  assert.equal(speechText('Use clips[BLANK_AUDIO] now.'), 'Use clips[BLANK_AUDIO] now.');
});

test('automatic model choice requires hardware acceleration and headroom', () => {
  assert.equal(modelFor('auto', true, 8, 8), 'small');
  assert.equal(modelFor('auto', false, 8, 8), 'base');
  assert.equal(modelFor('auto', true, 4, 8), 'base');
  assert.equal(modelFor('auto', true, 8, 4), 'base');
  assert.equal(modelFor('base', true, 8, 8), 'base');
  assert.equal(modelFor('small', false, 4, 4), 'small');
});

test('stopping during a model download cancels the request without retrying', async t => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'caches');
  Object.defineProperty(globalThis, 'caches', {
    configurable: true, value: {open: async () => ({match: async () => undefined})}
  });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'caches', previous);
    else delete globalThis.caches;
  });
  const controller = new AbortController();
  const fetch = t.mock.method(globalThis, 'fetch', async (_, {signal}) => {
    controller.abort();
    signal.throwIfAborted();
  });
  const updates = [];
  await assert.rejects(prepare((_, info) => { if (info) updates.push(info); }, 'small', controller.signal),
    {name: 'AbortError'});
  assert.equal(fetch.mock.callCount(), 1);
  assert.match(fetch.mock.calls[0].arguments[0], /\/ggml-small-q8_0\.bin\?/);
  assert.deepEqual(updates, [{name: 'small', loaded: 0, size: 264464607}]);
});

test('same-language speech bypasses MT, mixed speech still needs it', () => {
  assert.deepEqual(core('ko').normalize('네, 감사합니다.'), { input: '네, 감사합니다.', direct: true });
  assert.equal(core('en').normalize('The build passed.').direct, true);
  for (const input of ['PDF 12쪽을 열어 주세요.', '첨부한 CSV를 3개 받았어요.', 'AI 연구는 기계가 지능적 행동을 요구하는']) {
    assert.deepEqual(core('ko').normalize(input), { input, direct: true });
    assert.equal(core('en').normalize(input).direct, false);
  }
  for (const text of ['Open the PDF 12쪽을 열어 주세요.', 'STOP 지금 멈춰요.', 'AI research를 검토합니다.', 'AI2 모델을 씁니다.']) {
    assert.equal(core('ko').normalize(text).direct, false);
  }
  for (const target of ['ko', 'en']) assert.equal(core(target).normalize('API가 준비됐나요?').direct, false);
});

test('an unsupported language can only be retried with recent independent speech evidence', async () => {
  const read = (language, result, avgLogprob = -0.2, noSpeechProb = 0.01) => ({
    language, result, languageProb: 0.93, segments: [{ avgLogprob, noSpeechProb }]
  });
  const evidence = languageEvidence();
  const english = read('en', 'We have four items.');
  const unreliable = read('mi', 'Uncertain phrase', -1.2);
  const unexpected = () => assert.fail('unjustified retry');
  assert.equal(await evidence.recover(2, unreliable, 0, unexpected), undefined);
  evidence.observe(2, english, 0);
  for (const result of [read('ko', '네 가지입니다.', -1.3), read('en', 'Four items.', -1.4),
    read('de', 'Wir fangen an.'), read('mi', 'Music', -1.3, 0.6)]) {
    assert.equal(await evidence.recover(2, result, 100, unexpected), undefined);
  }
  for (const alt of [read('en', 'Not reliable.', -0.8), read('en', 'Repeat me. '.repeat(6)),
    read('en', 'Not speech.', -0.1, 0.9), read('ko', '회의를 시작합니다.')]) {
    assert.equal(await evidence.recover(2, unreliable, 200, () => alt), undefined);
  }
  for (const original of [unreliable, read('mi', 'Maiai i '.repeat(8))]) {
    const answer = await evidence.recover(3, original, 4200, lang => {
      assert.equal(lang, 'en');
      return english;
    });
    assert.deepEqual(answer, { text: english.result });
  }
  // A successful retry alone cannot force the following turn.
  assert.equal(await evidence.recover(4, unreliable, 4500, unexpected), undefined);
  assert.equal(await evidence.recover(3, unreliable, 15000, unexpected), undefined);
  evidence.observe(5, read('ko', '회의를 시작합니다.'), 18000);
  assert.deepEqual(await evidence.recover(5, unreliable, 19000, lang => {
    assert.equal(lang, 'ko');
    return read('ko', '네 가지입니다.');
  }), { text: '네 가지입니다.' });
});

test('a clear opening can guide the next draft through a language flip', () => {
  const reading = (result, language, avgLogprob, noSpeechProb = 0.12) => ({
    result, language, languageProb: 0.71, segments: [{ avgLogprob, noSpeechProb }]
  });
  const evidence = languageEvidence();
  const next = reading('Do I have a moza?', 'mi', -0.84);
  evidence.observe(1, reading('Do I have', 'en', -0.48), 0);
  assert.equal(evidence.confirm(1, next), undefined);
  evidence.observe(1, reading('Do I have', 'en', -0.14), 0);
  assert.equal(evidence.confirm(1, next), 'en');
  assert.equal(evidence.confirm(2, next), undefined);
  assert.equal(evidence.confirm(1, reading(next.result, 'ko', -0.84)), undefined);
  assert.equal(evidence.confirm(1, reading(next.result, 'mi', -0.96)), undefined);
  assert.equal(evidence.confirm(1, reading(next.result, 'mi', -0.84, 0.2)), undefined);
  assert.equal(evidence.confirm(1, reading('Do you have a mover?', 'mi', -0.84)), undefined);
});

test('long loops recover only a corroborated opening in the current turn', async () => {
  const speech = result => ({
    result, language: 'en', languageProb: 0.73, segments: [{ avgLogprob: -0.44, noSpeechProb: 0.03 }]
  });
  const loop = { ...speech('i te rei '.repeat(8)), language: 'mi' };
  const evidence = languageEvidence();
  const unexpected = () => assert.fail('unexpected decode');
  const reading = speech('In this meeting? Yes, I do have a conflict of interest.');
  evidence.observe(4, speech('In this meeting.'), 0);
  assert.equal(evidence.confirm(4, speech('In this meeting? Yes, I do.')), 'en');
  assert.equal(evidence.confirm(4, { ...reading, language: 'mi' }), 'en');
  assert.equal(evidence.confirm(4, { ...reading, language: 'ko' }), undefined);
  assert.equal(evidence.confirm(4, loop), undefined);
  assert.equal(await evidence.recover(5, loop, 2000, unexpected, 1100, 12000), undefined);
  assert.equal(await evidence.recover(4, loop, 2000, unexpected, 2100, 12000), undefined);
  assert.equal(await evidence.recover(4, loop, 2000, () => speech('A different topic.'), 1100, 12000), undefined);
  assert.deepEqual(await evidence.recover(4, loop, 2000, () => reading, 1100, 12000), { text: reading.result });
  assert.equal(evidence.confirm(5, reading), undefined);
  assert.equal(evidence.confirm(4, speech('We changed the schedule.')), undefined);
});

test('a short pause alone cannot switch recognition languages', async () => {
  const audio = new Float32Array(40000).fill(0.1);
  const phrase = (language, result) => ({
    language, result, languageProb: 0.99, segments: [{ avgLogprob: -0.3, noSpeechProb: 0.1 }]
  });
  const left = phrase('ko', '오늘 저녁에');
  const right = phrase('en', 'Call the client.');
  const unsure = { ...left, languageProb: 0.71 };
  const unexpected = () => assert.fail('unnecessary decode');
  assert.equal(await separateLanguages(audio, unsure, null, unexpected), undefined);
  audio.fill(0, 16000, 17600);
  assert.equal(await separateLanguages(audio, left, 'ko', unexpected), undefined);
  assert.equal(await separateLanguages(audio, { ...unsure, result: '12만 원' }, null, unexpected), undefined);
  for (const other of [left, { ...right, languageProb: 0.55 }, { ...right, result: 'OK.' },
    { ...right, result: 'Call at 5.' }, { ...right, segments: [] }]) {
    const pair = [left, other];
    assert.equal(await separateLanguages(audio, unsure, null, () => pair.shift()), undefined);
  }
  const pair = [left, right];
  assert.deepEqual(await separateLanguages(audio, unsure, null, () => pair.shift()),
    { text: '오늘 저녁에 Call the client.', boundary: left.result.length });
});

test('short Korean switches require matching independent readings on either side', async () => {
  const audio = new Float32Array(40000).fill(0.1);
  audio.fill(0, 16000, 17600);
  const ko = { language: 'ko', result: '자료를 확인해 주세요.', languageProb: 0.48,
    segments: [{ avgLogprob: -0.3, noSpeechProb: 0.04 }] };
  const en = { ...ko, language: 'en', result: 'Before the talk.', languageProb: 0.96 };
  for (const [first, second] of [[ko, en], [en, ko]]) {
    const samples = [];
    const readings = [first, second, { ...ko, result: '자료를 확인해 주세요' }];
    const result = await separateLanguages(audio, ko, null, pcm => {
      samples.push(pcm.length);
      return readings.shift();
    });
    assert.notEqual(samples[2], samples[first === ko ? 0 : 1]);
    assert.deepEqual(result, { text: first.result + ' ' + second.result, boundary: first.result.length });
    for (const check of [{ ...ko, result: '자료를 삭제해 주세요.' }, { ...ko, language: 'ja' },
      { ...ko, languageProb: 0.1 }, { ...ko, segments: [] }]) {
      const pair = [first, second, check];
      assert.equal(await separateLanguages(audio, ko, null, () => pair.shift()), undefined);
    }
  }
});

test('a confirmed language switch keeps both phrases in the original and translates just one', async () => {
  for (const [target, phrase, input, output, expected] of [
    ['ko', 'Call the client.', 'Call the client.', '고객에게 전화하세요.', '오늘 저녁에 고객에게 전화하세요.'],
    ['en', 'Call the client.', '오늘 저녁에', 'This evening,', 'This evening, call the client.'],
    ['en', 'Check the file', '오늘 저녁에', 'Tonight.', 'Tonight, check the file.'],
    ['en', 'Alice the designer called.', '오늘 저녁에', 'This evening,', 'This evening, Alice the designer called.']
  ]) {
    const calls = [], rows = [], errors = [];
    const text = '오늘 저녁에 ' + phrase;
    const pipeline = stream({
      asr: { transcribe: async () => ({ text, boundary: '오늘 저녁에'.length }) },
      translator: { translate: async value => { calls.push(value); return output; } },
      emit: row => rows.push(row), fail: error => errors.push(error)
    }, core(target));
    const pcm = new Int16Array(new Uint8Array(readFileSync('support/sample.pcm')).buffer);
    for (let i = 0; i < pcm.length; i += 640) pipeline.push(pcm.subarray(i, i + 640));
    await pipeline.finish();
    assert.deepEqual(errors, []);
    assert.deepEqual(calls, [input]);
    assert.equal(rows.at(-1).target_text, expected);
    assert.equal(rows.at(-1).source_text, text.endsWith('.') ? text : text + '.');
    assert.equal(rows.at(-1).final, true);
  }
});

test('an English time cue and translated request share a sentence', async () => {
  for (const [prefix, expected] of [
    ['After the meeting', 'After the meeting, please send the notes.'],
    ['Before the call.', 'Before the call, please send the notes.'],
    ['Later today.', 'Later today, please send the notes.'],
    ['Later we left.', 'Later we left. Please send the notes.'],
    ['After the call?', 'After the call? Please send the notes.'],
    ['We agreed.', 'We agreed. Please send the notes.']
  ]) {
    const rows = [];
    const pipeline = stream({
      asr: { transcribe: async () => ({ text: prefix + ' 메모를 보내 주세요.', boundary: prefix.length }) },
      translator: { translate: async () => 'Please send the notes.' },
      emit: row => rows.push(row), fail: assert.fail
    }, core('en'));
    const pcm = new Int16Array(new Uint8Array(readFileSync('support/sample.pcm')).buffer);
    for (let i = 0; i < pcm.length; i += 640) pipeline.push(pcm.slice(i, i + 640));
    await pipeline.finish();
    assert.equal(rows.at(-1).target_text, expected);
  }
});

test('spoken amounts, currency loss and wrong-script responses', () => {
  const en = core('en'), ko = core('ko');
  const { input } = en.normalize('예산은 엔화가 아니라 일억 오천만 원입니다.');
  assert.match(input, /150,000,000/);
  assert.ok(en.checked(input, 'The budget is 150,000,000 won, not the yen.'));
  assert.equal(en.checked(input, 'The budget is 100 million won, not the yen.'), '');
  assert.equal(ko.checked('The budget is 150 million won, not yen.', '예산은 1500만원이 아니라 1만원이다.'), '');
  const rand = 'We plan to spend 39.5 billion Rand over the next three financial years.';
  assert.ok(ko.checked(rand, '향후 3년간 395억 랜드를 지출할 계획입니다.'));
  assert.equal(ko.checked(rand, '향후 3년간 39.5억 랜드를 지출할 계획입니다.'), '');
  assert.equal(ko.checked(rand, '향후 3년간 395억 달러를 지출할 계획입니다.'), '');
  assert.equal(ko.checked('The plan is 120 billion RAN.', '계획은 1,200억 개의 RAN입니다.'), '');
  assert.ok(ko.checked("Ms. O'Neill. Yes. Mr. Patel. Yes.", '오닐 씨. 네. 파텔 씨. 네.'));
  assert.equal(ko.checked('Ms. Chen measured 20 ms.', '첸 씨는 20초를 측정했습니다.'), '');
  assert.equal(en.checked('알겠습니다.', '好的。'), '');
  assert.equal(ko.checked('Do not delete the backup.', '백업을 삭제하세요.'), '');
});

test('a pull request needs a code context and quoted words retain their spelling', () => {
  const en = core('en'), ko = core('ko');
  assert.equal(en.normalize('빌드가 통과하면 풀 리퀘스트를 병합하세요.').input,
    '빌드가 통과하면 pull request를 병합하세요.');
  assert.equal(en.normalize('새 브랜치에 풀리퀘스트가 있습니다.').input,
    '새 브랜치에 pull request가 있습니다.');
  assert.equal(ko.normalize('Merge this pull request.').input, 'Merge this PR.');
  assert.equal(ko.normalize('Do not merge both PULL REQUESTS.').input, 'Do not merge both PRs.');
  for (const text of ['풀 리퀘스트가 무슨 뜻인가요?', '코드 리뷰에 “풀 리퀘스트”라고 썼어요.']) {
    assert.equal(en.normalize(text).input, text);
  }
  for (const text of ['They sent a pull request.', 'The branch is named "pull request".']) {
    assert.equal(ko.normalize(text).input, text);
  }
});

test('Korean time units require both an explicit time context and the seconds suffix', () => {
  const en = core('en');
  assert.equal(en.normalize('지연 시간이 30mm초에서 12.5mm초로 줄었습니다.').input,
    '지연 시간이 30밀리초에서 12.5밀리초로 줄었습니다.');
  for (const text of ['지연 시간은 30ms입니다.', '30mm초로 설정합니다.', '시간당 35mm초과입니다.',
    '시간은 "30mm초"로 입력하세요.', '시간당 30mm의 비가 내렸습니다.']) {
    assert.equal(en.normalize(text).input, text);
  }
});

test('a translated duration cannot repeat a superseded unit', () => {
  const en = core('en'), ko = core('ko');
  const minutes = '저장 시간은 15분입니다.', seconds = '저장 시간은 15초입니다.';
  const updated = 'The save time is 15 minutes.', previous = 'The save time is 15 seconds.';
  assert.equal(en.checked(minutes, previous), '');
  assert.equal(en.checked(minutes, updated), updated);
  assert.equal(en.checked(minutes, 'The save time is 900 seconds.'), 'The save time is 900 seconds.');
  assert.equal(ko.checked(updated, seconds), '');
  assert.equal(ko.checked(updated, minutes), minutes);
});

test('data rates distinguish bits from bytes in both directions', () => {
  assert.equal(core('ko').checked('Read at 60 MB/s.', '60 메가비트/초에 도달했습니다.'),
    '60 메가바이트/초에 도달했습니다.');
  assert.equal(core('en').checked('업로드 속도가 80MB/s까지 나왔어요.', 'It peaked at 80 Mbps.'),
    'It peaked at 80 MB/s.');
});

test('technical hints apply to services and leave medical speech alone', () => {
  const source = 'Run a health check on the server.';
  assert.equal(core('ko').normalize(source).input, source);
  assert.equal(core('ko').checked(source, '서버에서 건강 체크를 실행하세요.'),
    '서버에서 상태 검사를 실행하세요.');
  assert.equal(core('en').normalize('서버 점검 시간을 정했어요.').input,
    '서버 maintenance window을 정했어요.');
  const personal = 'I sent my health check results to the server.';
  assert.equal(core('ko').checked(personal, '제 건강 검사 결과를 서버에 보냈어요.'), '제 건강 검사 결과를 서버에 보냈어요.');
});

test('a strict lower bound keeps the same number and unit without a second translation', () => {
  const ko = core('ko');
  for (const [source, output, expected] of [
    ['We need more than 32 GB of memory.', '32GB 이상의 메모리가 필요합니다.', '32GB가 넘는 메모리가 필요합니다.'],
    ['We need more than three days.', '3일 이상이 필요합니다.', '3일보다 더 필요합니다.'],
    ['We need more than one million won.', '백만원 이상이 필요합니다.', '백만원보다 더 필요합니다.'],
    ['We need more than 15 users.', '15명 이상의 사용자가 필요합니다.', '15명이 넘는 사용자가 필요합니다.'],
    ['More than 30 people signed up.', '30명 이상이 가입했습니다.', '30명 넘게 가입했습니다.'],
    ['The budget is more than two million won.', '예산은 200만원 이상이다.', '예산은 200만원을 넘는다.'],
    ['Do not allocate more than 8 GB of memory.', '8GB 이상의 메모리를 할당하지 마십시오.', '8GB가 넘는 메모리를 할당하지 마십시오.'],
    ['The delay is more than 120 ms.', '지연은 120밀리초 이상입니다.', '지연은 120밀리초를 넘습니다.'],
    ['It takes more than 5 minutes.', '5분 이상 걸립니다.', '5분 넘게 걸립니다.'],
    ['We need more than 10 percent.', '10퍼센트 이상이 필요합니다.', '10퍼센트보다 더 필요합니다.']
  ]) assert.equal(ko.checked(source, output), expected);
  const translated = '32GB 이상의 메모리가 필요합니다.';
  for (const source of ['We need at least 32 GB of memory.', 'No more than 32 GB of memory.',
    'We need “more than 32 GB” of memory.']) {
    assert.equal(ko.checked(source, translated), translated);
  }
  assert.equal(ko.checked('We need more than 120 milliseconds.', '80밀리초 이상이 필요합니다.'), '');
});

test('a single inclusive technical limit keeps its endpoint in the MT input', () => {
  const en = core('en');
  for (const [source, input] of [
    ['메모리간 32GB 이상 필요합니다.', '메모리가 최소 32GB 필요합니다.'],
    ['인스턴스가 16개 이하 필요합니다.', '인스턴스가 최대 16개 필요합니다.'],
    ['대기 시간이 150밀리초 이하입니다.', '대기 시간이 최대 150밀리초입니다.'],
    ['대기시간은 70mm초 이하여야 합니다.', '대기시간은 최대 70밀리초여야 합니다.'],
    ['지연은 17 밀리초 이하여야 합니다.', '지연은 최대 17 밀리초여야 합니다.'],
    ['응답 시간은 45ms 이하여야 합니다.', '응답 시간은 최대 45ms여야 합니다.'],
    ['할인율은 10.5% 이상입니다.', '할인율은 최소 10.5%입니다.']
  ]) assert.equal(en.normalize(source).input, input);
  for (const source of [
    '메모리가 32GB 초과 필요합니다.', '할인율은 5% 미만입니다.', 'CPU에 이상이 있습니다.',
    '최소 4명 이상 필요합니다.', '3분 이상 걸리지 않습니다.', '오차는 -5% 이상입니다.',
    '3개 이상 8개 이하입니다.', '“10명 이상 필요합니다.”', '처리 시간이 1시간 30분 이상입니다.'
  ]) assert.equal(en.normalize(source).input, source);
});

test('an outage requires operational context and excludes medical terminology', () => {
  const en = core('en');
  assert.match(en.normalize('복구가 늦으면 장애의 여판은 더 커집니다.').input, /outage의 여파는/u);
  for (const line of ['청각 장애의 여판은 더 커질 수 있습니다.', '장애의 여판은 커집니다.',
    '대응이 늦으면 수면 장애의 여판은 커집니다.', '운영 문서에 “장애의 여판은 더 커집니다.”라고 적혀 있습니다.']) {
    assert.equal(en.normalize(line).input, line);
  }
});

test('a time-of-day phrase shared by two meeting hours preserves both endpoints', () => {
  const ko = core('ko');
  for (const [from, to] of [
    ['meeting from 2 to 3 in the afternoon', 'meeting from 14:00 to 15:00'],
    ['session from three to two in the afternoon', 'session from 15:00 to 14:00'],
    ['interview from 9 to 11 in the morning', 'interview from 09:00 to 11:00'],
    ['call from six to eight in the evening', 'call from 18:00 to 20:00']
  ]) assert.equal(ko.normalize('We moved the ' + from + '.').input, 'We moved the ' + to + '.');
  for (const s of ['We moved the meeting from 9 to 2 in the afternoon.',
    'I changed the class from 12 to 3 in the morning.', 'We moved from 2 to 3 in the afternoon.',
    'We expanded the meeting from 2 to 3 hours in the afternoon.',
    'He said “move the meeting from 2 to 3 in the afternoon”.']) assert.equal(ko.normalize(s).input, s);
  const {input} = ko.normalize('We moved the meeting from 2 to 3 in the afternoon.');
  const text = '우리는 회의를 14:00에서 15:00으로 옮겼습니다.';
  assert.equal(ko.checked(input, text), text);
  for (const wrong of ['회의를 15:00에서 14:00으로 옮겼습니다.', '회의를 02:00에서 03:00으로 옮겼습니다.',
    '회의를 15:00으로 옮겼습니다.']) assert.equal(ko.checked(input, wrong), '');
});

test('mixed spoken and printed version separators require a software action', () => {
  const en = core('en');
  const {input} = en.normalize('버전이 점 4.1을 설치하세요.');
  assert.equal(input, '버전 2.4.1을 설치하세요.');
  assert.equal(en.checked(input, 'Install version 2.4.1.'), 'Install version 2.4.1.');
  assert.equal(en.checked(input, 'Install version 2.4.10.'), '');
  assert.equal(en.normalize('버전 삼 점 12.5로 업데이트하세요.').input, '버전 3.12.5로 업데이트하세요.');
  for (const s of ['버전이 점 4.1', '버전 이점 4.1을 기록했습니다.', '버전 관리의 이점이 있습니다.',
    '버전 이점일점삼.4', '“버전이 점 4.1을 설치하세요.”']) assert.equal(en.normalize(s).input, s);
});

test('speech corrections require matching units or a clear technical context', () => {
  const en = core('en'), ko = core('ko');
  assert.equal(en.normalize('서버는 8코에 64GB 메모리입니다.').input, '서버는 8코어에 64GB 메모리입니다.');
  assert.equal(en.normalize('32코의 256기가 메모리가 있습니다.').input, '32코어의 256GB 메모리가 있습니다.');
  assert.equal(en.normalize('트랙픽 분산을 위해 클라우드 플레오를 액티백티브로 운영합니다.').input,
    '트래픽 분산을 위해 Cloudflare를 Active-Active로 운영합니다.');
  assert.equal(en.normalize('네트워크를 서비스맷으로 전환합니다.').input, '네트워크를 service mesh로 전환합니다.');
  assert.equal(ko.normalize('LACENSE dropped from 50 milliseconds to 30 milliseconds.').input,
    'Latency dropped from 50 milliseconds to 30 milliseconds.');
  for (const text of ['한 코에 두 번 걸어 주세요.', '16코에 8줄을 뜹니다.', '클라우드 플레오는 무슨 뜻인가요?',
    '서버에서 “클라우드 플레오”를 검색하세요.', '여기 서비스맷으로 바꿔주세요.']) {
    assert.equal(en.normalize(text).input, text);
  }
  for (const text of ['License dropped to 50 milliseconds.', 'Lacense fell by 8 percent.',
    'The motion carries the load.', 'The sign says "Motion carries."']) {
    assert.equal(ko.normalize(text).input, text);
  }
  assert.equal(ko.normalize('All in favor. Motion carries.').input,
    'All in favor. The proposal was approved.');
});

test('Chrome shares the meeting and deadline clarifications without changing literal speech', () => {
  const ko = core('ko');
  assert.match(ko.normalize('Are council happy if we take them together?').input, /members agree/);
  assert.match(ko.normalize('Can I get a mover and seconder for items 4 to 8?').input,
    /a proposer and a supporter .*4 to 8/);
  const pair = ko.normalize('Do I have a mover and a second?').input;
  assert.equal(pair, ko.normalize('Do I have a mover and a seconder?').input);
  assert.equal(ko.checked(pair, '의제에 대한 제안자와 지지자가 있습니까?'),
    '의제에 대한 발의자와 재청자가 있습니까?');
  assert.equal(ko.checked('A proposer and a supporter.', '제안자와 지지자.'), '제안자와 지지자.');
  assert.match(ko.normalize('Do we have a second? Second. All in favor?').input,
    /formally support this proposal\? I formally support/);
  assert.equal(ko.normalize('Seconder. Thanks Bruce. All in favour?').input,
    'Is there anyone to formally support this proposal? Thanks Bruce. All in favour?');
  assert.equal(ko.normalize('Seconder?').input, 'Seconder?');
  assert.match(ko.normalize('The delivery is due within a quarter.').input, /within three months/);
  for (const text of ['Do we have a second? Second.', 'Can I get a mover for the sofa?',
    'Can we get a mover and a second truck?', 'He said “Do I have a mover and a second?”',
    'The team scored within a quarter.', 'The sign says “The floor is yours.”']) {
    assert.equal(ko.normalize(text).input, text);
  }
});

test('meeting headings and questions preserve the agenda meaning without changing literal speech', () => {
  const ko = core('ko');
  for (const [source, input] of [
    ['Declaration of interests.', '이해관계 신고.'],
    ['Disclosure of members’ interests', '위원 이해관계 신고'],
    ['Roll call vote.', '호명 투표.']
  ]) assert.deepEqual(ko.normalize(source), {input, direct:true});
  const meeting = ko.normalize('Are there any apologies for this meeting?').input;
  assert.equal(meeting, 'Are there any notices of absence for this meeting?');
  assert.match(ko.normalize("She can't be here today. Please note her apologies.").input, /can't attend today/);
  assert.match(ko.normalize('A little small talk can break the ice.').input, /ease the awkwardness/);
  for (const text of ["She can't be here today, but she'll join remotely. Please note her apologies.",
    'Please break the ice with a hammer.', 'Say your name before you break the ice on the lake.']) {
    assert.equal(ko.normalize(text).input, text);
  }
  assert.equal(ko.checked(meeting, '이 회의에 대한 결석 통지가 있습니까?'), '이 회의에 대한 불참 통보가 있습니까?');
  const opening = ko.normalize('We will start with apologies and declarations of interest.').input;
  assert.equal(ko.checked(opening, '부재에 대한 통지 및 관련 이해 관계의 공개로 시작합니다.'),
    '불참 통보 및 이해관계 신고로 시작합니다.');
  assert.match(ko.normalize('Do any members wish to declare an interest?').input, /disclose any relevant interests/);
  assert.match(ko.normalize('No members declared any interest.').input, /reported any relevant interests/);
  assert.match(ko.normalize('Can we take the minutes as read?').input, /consider the meeting minutes/);
  for (const text of [
    'My apologies for missing the meeting.', 'Are there any apologies for the meeting starting late?',
    'They received apologies for absence of a wheelchair ramp.', 'No members declared any interest income.',
    'Do any members wish to declare an interest in the role?', 'Can we take the minutes as reading material?',
    'The minutes', 'Second.', 'He asked “Can we take the minutes as read?”'
  ]) assert.equal(ko.normalize(text).input, text);
});

test('over distinguishes a headcount from authority or duration', () => {
  const ko = core('ko');
  const people = '1,400명 이상의 학생이 있습니다.';
  assert.equal(ko.checked('We have over 1400 students.', people), '1,400명이 넘는 학생이 있습니다.');
  assert.equal(ko.checked('More than 1400 students enrolled.', people), '1,400명이 넘는 학생이 있습니다.');
  for (const text of ['She presides over 1400 students.', 'There are no more than 1400 students.',
    'He has control over 1400 students.', 'We enrolled at least 1400 students.']) {
    assert.equal(ko.checked(text, people), people);
  }
  assert.equal(ko.checked('She has over 3 days to reply.', '답변에 3일 이상이 필요합니다.'),
    '답변에 3일 이상이 필요합니다.');
});

test('a Korean transition keeps its boundary as the recognizer drops punctuation', () => {
  const en = core('en');
  for (const sentence of [
    '마찬가지죠. 그럼 다음 안건을 살펴보겠습니다.',
    '사용량에 따라 과금이 되고요. 다양한 요금제가 있습니다.',
    '점검을 마쳤죠. 그래서 다시 시작했습니다.'
  ]) assert.equal(en.normalize(sentence.replace('. ', ' ')).input, sentence);
  for (const text of ['다시 보시죠 라고 말했습니다.', '예상대로 되고요 대신할 사람도 있습니다.',
    '표지에는 “그렇죠 그럼”이라고 적혀 있어요.', '한 번만 결제하면 되고요 추가 요금은 없습니다.']) {
    assert.equal(en.normalize(text).input, text);
  }
});

test('numbered hardware and long Korean clauses keep their meaning in translator input', () => {
  const en = core('en');
  const one = '인스턴스 열대를 한 시간 실행하면 같은 비용이 발생하게 되고요';
  const two = '작업이 많으면 컴퓨터 열두 대를 추가할 수 있습니다.';
  assert.equal(en.normalize(one + ' ' + two).input,
    one.replace('열대를', '10대를') + '. ' + two.replace('열두 대를', '12대를'));
  assert.equal(en.normalize('서버 세 대를 추가했습니다.').input, '서버 3대를 추가했습니다.');
  for (const text of ['서버 세대가 바뀌었어요.', '열대 지역에 서버를 설치했어요.',
    '지금은 조용하고요 이후에 확인해요.', '그는 “인스턴스 열대”라고 썼어요.']) {
    assert.equal(en.normalize(text).input, text);
  }
  assert.equal(en.normalize('오늘은 일찍 끝납니다. 내일 다시 만나요.').input, '오늘은 일찍 끝납니다. 내일 다시 만나요.');
});

test('Whisper restores a Korean phrase only with matching evidence from this turn', () => {
  function revise(before, after, id = 1) {
    const session = core('en');
    session.assemble({ id: 1, start: 0, end: 1100, mode: 0, text: before });
    return session.assemble({ id, start: id === 1 ? 0 : 2000, end: 3300, mode: 1, text: after }).at(-1)?.source_text;
  }
  for (const after of ['2파일은 삭제하지 마세요.', '2파 1은 삭제하지 마세요.']) {
    assert.equal(revise('이 파일은 삭제', after), '이 파일은 삭제하지 마세요.');
    assert.equal(revise('이 파일은 변경', after), after);
    assert.equal(revise('이 파일은 삭제', after, 2), after);
  }
  assert.equal(revise('이 시간은 조금', '2시간은 조금 깁니다.'), '2시간은 조금 깁니다.');
  assert.equal(revise('다음 회의는 월요일', '다음 회 이는 월요일입니다.'), '다음 회의는 월요일입니다.');
  assert.equal(revise('다음 회차는 월요일', '다음 회 이는 월요일입니다.'), '다음 회 이는 월요일입니다.');
});

test('only a rejected final amount gets a retry, checked against the original', async () => {
  const ko = core('ko');
  const { input } = ko.normalize('The budget is 150 million won, not yen.');
  const corrected = '예산은 엔이 아닌 150,000,000원입니다.';
  const calls = [];
  const translator = { translate(text) {
    calls.push(text);
    return text.includes('[A1]') ? '예산은 엔이 아닌 [A1]원입니다.' : '예산은 1500만원이 아니라 1만원이다.';
  } };
  assert.equal(await translateChecked(ko, translator, input, { confirmed: () => false }), '');
  assert.deepEqual(calls, [input]);
  assert.equal(await translateChecked(ko, translator, input), corrected);
  assert.deepEqual(calls.slice(1), [input, 'The budget is ₩[A1], not yen.']);
  assert.equal(await translateChecked(ko, translator, input, { current: () => false }), '');
  assert.equal(calls.length, 4);
  for (const text of ['About 2,000 won the lottery.', 'She said "2,000 won."',
    '2,000 won, 5,000 yen.', 'Pay [A1] 2,000 won.', '-2,000 won.']) {
    assert.equal(ko.retry(text), null);
  }
  assert.deepEqual(ko.retry('Total: 12,000 yen.'), ['Total: [A1] yen.', '12,000']);
  assert.deepEqual(ko.retry('Price: 1,234.50 euros.'), ['Price: [A1] euros.', '1,234.50']);
  assert.equal(core('en').retry('1,500 won.'), null);
  for (const result of ['예산은 엔이 아닌 원입니다.', '[A1]원과 [A1]원', '[A1]원과 300원', '[A1]엔입니다.']) {
    const broken = {translate: text => text.includes('[A1]') ? result : '예산은 100원입니다.'};
    assert.equal(await translateChecked(ko, broken, input), '');
  }
});

test('foreign-only drafts cannot flash or confirm a stale English or Korean line', () => {
  for (const target of ['en', 'ko']) {
    const session = core(target);
    const draft = { id: 1, start: 0, end: 1200, mode: 0 };
    assert.deepEqual(session.assemble({ ...draft, text: '我啊. .' }), []);
    const valid = { ...draft, text: 'API v2.1로 배포합니다.' };
    const expected = core(target).assemble(valid);
    assert.ok(expected[0].source_text.startsWith('API'));
    assert.deepEqual(session.assemble(valid), expected);
    assert.deepEqual(session.assemble({ ...draft, mode: 1, text: '嗯。' }), [{ type: 'remove', id: '1' }]);
    assert.deepEqual(session.assemble({ mode: 3, end: 1800 }), []);
  }
});

test('isolated sessions, withdrawn drafts and repeated decoding loops', () => {
  const a = core('en'), b = core('en');
  const phrase = '사용할 수 있는 기기 중에서 가장 빠른 기기를 생각해보니 ';
  const job = { id: 1, start: 0, end: 4200, mode: 0, text: phrase.repeat(12) };
  const rows = a.assemble(job);
  assert.equal(rows[0].source_text, phrase.trim());
  assert.deepEqual(b.assemble({ ...job, mode: 1, text: '' }), []);
  assert.deepEqual(a.assemble({ ...job, mode: 1, text: '' }), [{ type: 'remove', id: '1' }]);
  assert.deepEqual(a.assemble({ mode: 3, end: 5000 }), []);
});

test('a looping final can end mid-cycle without losing the first complete sentence', () => {
  const session = core('en');
  const prefix = '다음 서버 점검은 금요일 오전';
  const draft = { id: 1, start: 0, end: 5400, mode: 0, text: prefix + ' 일정을 제외하고는' };
  session.assemble(draft);
  const rows = session.assemble({ ...draft, end: 6200, mode: 1,
    text: prefix + ' 일정을 ' + '제외하고는 오류를 '.repeat(15) });
  rows.push(...session.assemble({ end: 8500, mode: 3 }));
  assert.equal(rows.at(-1).source_text.replace(/\.$/, ''), draft.text);
  for (const copies of [2, 15]) {
    const text = 'This is important. ' + 'Please double check it. '.repeat(copies);
    const [line] = core('ko').assemble({ id: 1, start: 0, end: 5200, mode: 1, text });
    assert.equal(line.source_text, 'This is important. ' + 'Please double check it. '.repeat(copies === 2 ? 2 : 1).trim());
  }
});

test('changing amounts and open Korean predicates keep their topic without truncating the final', () => {
  for (const [language, drafts, topic, confirmed] of [
    ['ko', ['The budget is 300.', 'The budget is 350.'], 'The budget is…', 'The budget is 350 million won.'],
    ['ko', ['Use version 2.0.', 'Use version 2.1.1.'], 'Use version…', 'Use version 2.1.3.'],
    ['ko', ['Latency dropped from a hundred.', 'Latency dropped from 120 to 8.'],
      'Latency dropped…', 'Latency dropped from 120 to 80 milliseconds.'],
    ['en', ['금리는 0.2%', '금리는 0.25%'], '금리는…', '금리는 0.25%포인트 올랐습니다.'],
    ['en', ['이 파일은 삭제', '이 파일은 삭제하지'], '이 파일은…', '이 파일은 삭제하지 마세요.']
  ]) {
    const session = core(language);
    const push = (text, end, mode) => session.assemble({id:1, start:0, end, mode, text});
    drafts.forEach((text, index) => {
      const rows = push(text, 1120 + 640 * index, 0);
      assert.equal(rows[0]?.source_text, topic, text);
    });
    const rows = push(confirmed, 3200, 1);
    assert.equal(rows[0]?.source_text, confirmed);
    assert.equal(rows[0].final, true);
  }
});

test('shortening a preview never exposes the first digits of an unfinished amount', () => {
  for (const [text, visible] of [
    ['The budget is 300 and', 'The budget is…'],
    ['The charge is   2,500 for a', 'The charge is…'],
    ['The cost went from 50 to 80 and', 'The cost went…'],
    ['We need 16 of the', 'We need…'],
    ['The limit is 8 GB of', 'The limit is…'],
    ['We need a copy of the', 'We need a copy']
  ]) {
    const [row] = core('ko').assemble({id:1, start:0, end:1600, mode:0, text});
    assert.equal(row?.source_text, visible, text);
  }

  const session = core('ko');
  assert.deepEqual(session.assemble({id:1, start:0, end:1200, mode:1, text:'The budget is'}), []);
  const piece = {id:2, start:1400};
  const [draft] = session.assemble({...piece, end:2650, mode:0, text:'300 and'});
  assert.equal(draft.source_text, 'The budget is…');
  const [final] = session.assemble({...piece, end:4100, mode:1, text:'350 million won.'});
  assert.equal(final.id, draft.id);
  assert.equal(final.source_text, 'The budget is 350 million won.');
  assert.equal(final.final, true);
});

test('a complete Korean reason can preview before punctuation without closing the sentence', () => {
  const clause = '다른 팀의 검토가 늦어졌기 때문에';
  for (const punctuation of ['', ',', '.']) {
    const session = core('en');
    const draft = { id: 1, start: 0, end: 2200, mode: 0, text: clause + punctuation };
    const [preview] = session.assemble(draft);
    assert.equal(preview.source_text, draft.text);
    assert.equal(preview.final, false);
    const text = clause + ' 일정을 변경했습니다.';
    const [final] = session.assemble({ ...draft, end: 4100, mode: 1, text });
    assert.equal(final.id, preview.id);
    assert.equal(final.source_text, text);
    assert.equal(final.final, true);
  }
  assert.deepEqual(core('en').assemble({ id: 1, start: 0, end: 1200, mode: 0, text: '늦었기 때문에' }), []);
  for (const text of ['설치하려면', '업데이트를 한다면', '패치가 완료된다면']) {
    const [row] = core('en').assemble({ id: 1, start: 0, end: 1600, mode: 0, text });
    assert.equal(row.source_text, text);
    assert.equal(row.final, false);
  }
});

test('a brief hesitation cannot split a changing range in a long utterance', () => {
  const voice = Int16Array.from({ length: 1280 }, (_, i) =>
    Math.sin(i * Math.PI / 24) * (1 + Math.floor(i / 320)) * 1600);
  const quiet = new Int16Array(1280);
  for (const [text, pause] of [
    ['The margin went from 32.5% to 32.5%.', 400],
    ['The margin went from 32.3.', 400],
    ['That concludes this part of the presentation.', 160]
  ]) {
    const session = core('ko');
    for (let at = 0; at < 8800; at += 80) session.frame(voice, at, false, 1);
    session.assemble({ id: 1, start: 0, end: 8800, mode: 0, text });
    for (let elapsed = 80; elapsed <= pause; elapsed += 80) {
      const n = session.frame(quiet, 8720 + elapsed, false, 1);
      assert.equal(n < 0, elapsed === pause, text);
    }
  }
});

test('a tab can close a Korean sentence at a pause only with a recent, complete ending', () => {
  const voice = Int16Array.from({ length: 1280 }, (_, i) =>
    Math.sin(i * Math.PI / 24) * (1 + Math.floor(i / 320)) * 1600);
  const quiet = new Int16Array(1280);
  for (const [text, age, length, split] of [
    ['다음 화면을 확인하세요', 0, 5040, false],
    ['출시 일정을 다시 검토했습니다.', 160, 5040, true],
    ['다음 화면을 확인하세요.', 0, 5040, true],
    ['다음 화면을 확인하세요.', 480, 5040, false],
    ['다음 화면을 확인하세요.', 0, 2400, false],
    ['저장하려면 버튼을 누르고.', 0, 5040, false],
    ['안내 문구는 “버튼을 누르세요.', 0, 5040, false]
  ]) {
    const session = core('en');
    for (let at = 0; at < length; at += 80) session.frame(voice, at, false, 1);
    session.assemble({id:1, start:0, end:length - age, mode:0, text});
    for (let pause = 80; pause <= 320; pause += 80) {
      const n = session.frame(quiet, length + pause - 80, false, 1);
      assert.equal(n < 0, split && pause === 320, text);
    }
  }
});

test('a delayed draft can close an existing pause, never a resumed or a different turn', () => {
  const voice = Int16Array.from({ length: 1280 }, (_, i) =>
    Math.sin(i * Math.PI / 24) * (1 + Math.floor(i / 320)) * 1600);
  const quiet = new Int16Array(1280);
  const empty = new Int16Array();
  for (const resumed of [true, false]) {
    const session = core('en');
    const draft = end => session.assemble({ text: '이제 테스트를 시작합니다.', id: 1, start: 0, end, mode: 0 });
    for (let at = 0; at < 6400; at += 80) session.frame(voice, at, false, 1);
    draft(5600);
    for (let at = 6400; at < 6800; at += 80) assert.ok(session.frame(quiet, at, false, 1) > 0);
    if (resumed) session.frame(voice, 6800, false, 1);
    const now = resumed ? 6880 : 6800;
    draft(6480);
    assert.ok(session.frame(empty, now, false, 2) > 0);
    assert.equal(session.frame(empty, now, false, 1), (resumed ? now : -now) * 16);
    if (!resumed) assert.equal(session.frame(empty, now, false, 1), 0);
  }
});

test('real audio frames drain through the final caption and reject a wrong amount', async () => {
  const rows = [];
  let failure;
  const pipeline = stream({
    asr: { transcribe: async () => ({ text: 'The budget is 150 million won, not yen.' }) },
    translator: { translate: async () => '예산은 1500만원이 아니라 1만원이다.' },
    emit: row => rows.push(row),
    fail: error => { failure = error; }
  }, core('ko'));
  const pcm = new Int16Array(new Uint8Array(readFileSync('support/sample.pcm')).buffer);
  for (let i = 0; i < pcm.length; i += 640) pipeline.push(pcm.subarray(i, i + 640));
  await pipeline.finish();
  assert.ifError(failure);
  assert.ok(rows.at(-1)?.final);
  assert.equal(rows.at(-1).target_text, '');
  assert.match(rows.at(-1).source_text, /million/);
});

const settled = () => new Promise(resolve => setImmediate(resolve));

for (const gpu of [false, true]) {
  test(`a continuous ${gpu ? 'GPU' : 'CPU'} turn leaves room for the final`, async () => {
    const engine = core('ko');
    const decoded = [], errors = [], rows = [];
    const pipeline = stream({
      asr: { gpu, async transcribe(samples, final) {
        decoded.push([samples.length / 16, final]);
        return { text: 'The meeting continues.' };
      } },
      translator: { translate: () => '회의가 이어집니다.' },
      emit: row => rows.push(row), fail: error => errors.push(error)
    }, engine);
    const audio = Int16Array.from({ length: 1280 }, (_, i) =>
      Math.sin(i * Math.PI / 24) * (1 + Math.floor(i / 320)) * 1600);
    for (let at = 0; at < engine.maxUtterance; at += 80) {
      pipeline.push(audio);
      await settled();
    }
    await pipeline.finish();
    assert.deepEqual(errors, []);
    assert.deepEqual(decoded[0], [gpu ? 1120 : 1440, false]);
    assert.deepEqual(decoded.at(-1), [engine.maxUtterance, true]);
    assert.ok(decoded.at(-2)[0] < engine.maxUtterance - (gpu ? 400 : 0));
    assert.equal(rows.at(-1).final, true);
  });
}

// Feed one open window and its final. Durations are on the sample clock.
function replay({ first = 0, tail = 0, transcribe, translate, reject = false, revise, gpu = false, target }) {
  const rows = [], errors = [];
  const engine = revise ?? core(target ?? 'ko');
  const frame = new Int16Array(1280);
  let quiet = 0;
  const pipeline = stream({
    asr: { gpu, transcribe: async (...args) => ({ text: await transcribe(...args) }) }, translator: { translate },
    emit: row => rows.push(row), fail: error => errors.push(error)
  }, {
    frame(pcm, at, flush) {
      const end = at + pcm.length / 16;
      quiet = flush ? tail : first;
      return flush ? -end * 16 : end === 1600 || end === 2400 ? end * 16 : 0;
    },
    silence: () => quiet,
    samples: n => new Float32Array(n),
    assemble({mode, id, end, text}) {
      if (mode >= 2) return [];
      if (revise) return revise.assemble({mode, id, end, start: 0, text});
      return [text ? { id: String(id), source_text: text, start_ms: 0, end_ms: end, final: mode === 1 }
        : { id: String(id), type: 'remove' }];
    },
    measurementsChanged: engine.measurementsChanged,
    normalize: target ? engine.normalize : input => ({input, direct: false}),
    checked: target ? engine.checked : (_, output) => reject ? '' : output,
    retry: () => ''
  });
  async function advance(count) {
    for (let i = 0; i < count; i++) {
      pipeline.push(frame);
      await settled();
    }
  }
  return {
    rows, errors, draft: () => advance(20), update: () => advance(10), flush: () => pipeline.finish(),
    async finish() { await advance(4); await pipeline.finish(); }
  };
}

test('a queued final can take seconds on CPU, keep the draft visible while it runs', async () => {
  for (const gpu of [false, true]) {
    const draft = Promise.withResolvers();
    const final = Promise.withResolvers();
    const session = replay({
      gpu, transcribe: (_, complete) => complete ? final.promise : draft.promise,
      translate: input => input === 'Wait.' ? '기다리세요.' : '밖에서 기다리세요.'
    });
    await session.draft();
    await session.update();
    const done = session.flush();
    draft.resolve('Wait.');
    await settled();
    assert.equal(session.rows.at(-1)?.target_text, gpu ? undefined : '기다리세요.');
    final.resolve('Wait outside.');
    await done;
    assert.deepEqual(session.errors, []);
    assert.equal(session.rows.at(-1).target_text, '밖에서 기다리세요.');
    assert.equal(session.rows.at(-1).final, true);
  }
});

test('a slow draft never blocks recognition or overwrites its replacement', {timeout: 2000}, async () => {
  for (const final of ['confirmed', '']) {
    const delayed = Promise.withResolvers();
    const ending = Promise.withResolvers();
    const decoded = [];
    const session = replay({
      transcribe: (_, complete) => {
        decoded.push(complete);
        if (complete) ending.resolve();
        return complete ? final : 'draft';
      },
      translate: text => text === 'draft' ? delayed.promise : '확정'
    });
    await session.draft();
    const finished = session.finish();
    await ending.promise;
    await settled();
    assert.deepEqual(decoded, [false, true]);
    if (final) delayed.resolve('이전 번역');
    else delayed.reject(Error('Superseded'));
    await finished;
    assert.deepEqual(session.errors, []);
    const { rows } = session;
    assert.ok(rows.every((row,i) => i === 0 || row.revision > rows[i - 1].revision));
    assert.ok(!rows.some(row => row.target_text === '이전 번역'));
    if (final) {
      assert.equal(rows.at(-1).target_text, '확정');
      assert.equal(rows.at(-1).final, true);
    } else assert.equal(rows.at(-1).type, 'remove');
  }
});

test('a revised fragment cancels stale work without withdrawing the visible row', async () => {
  const previous = Promise.withResolvers();
  const drafts = ['We left.', 'We went to', 'We went to Paris.'];
  const session = replay({
    revise: core('ko'),
    transcribe: () => drafts.shift(),
    translate: text => text === 'We left.' ? previous.promise : '파리에 갔어요.'
  });
  await session.draft();
  assert.equal(session.rows.length, 1);
  await session.update();
  previous.resolve('떠났어요.');
  await settled();
  assert.equal(session.rows.length, 1);
  await session.finish();
  assert.deepEqual(session.errors, []);
  assert.equal(session.rows.at(-1).target_text, '파리에 갔어요.');
  assert.equal(session.rows.at(-1).id, session.rows[0].id);
  assert.equal(session.rows.at(-1).final, true);
});

test('an unchanged final reuses a pending translation and advances its end time', {timeout: 2000}, async () => {
  const delayed = Promise.withResolvers();
  const confirmed = Promise.withResolvers();
  let calls = 0;
  const session = replay({
    transcribe: (_, final) => {
      if (final) confirmed.resolve();
      return 'one';
    },
    translate: () => { calls++; return delayed.promise; }
  });
  await session.draft();
  const done = session.finish();
  await confirmed.promise;
  await settled();
  delayed.resolve('하나');
  await done;
  assert.equal(calls, 1);
  assert.deepEqual(session.errors, []);
  assert.equal(session.rows.at(-1).target_text, '하나');
  assert.equal(session.rows.at(-1).end_ms, 1920);
  assert.equal(session.rows.at(-1).final, true);
});

test('a silence-only result also consumes its closing pause just once', async () => {
  let calls = 0;
  const session = replay({
    first: 240, tail: 560,
    transcribe: () => { calls++; return ''; },
    translate: () => assert.fail('empty recognition must not be translated')
  });
  await session.draft();
  await session.finish();
  assert.equal(calls, 1);
  assert.deepEqual(session.errors, []);
  assert.equal(session.rows.at(-1).type, 'remove');
});

test('only an uninterrupted silent tail can reuse a full decode', async () => {
  for (const [first, tail] of [[240, 560], [320, 640], [400, 720], [240, 0], [320, 240]]) {
    const decoded = [];
    const session = replay({
      first, tail,
      transcribe: (pcm, final) => { decoded.push([pcm.length / 16, final]); return 'one'; },
      translate: () => '하나'
    });
    await session.draft();
    await session.finish();
    assert.deepEqual(session.errors, []);
    assert.deepEqual(decoded, tail >= 320 ? [[1600, true]] : [[1600, true], [1920, true]]);
    assert.equal(session.rows.at(-1).final, true);
  }
});

test('a rejected preview clears a previous translation before the final', async () => {
  const session = replay({transcribe: () => 'one', translate: () => '둘', reject: true});
  await session.draft();
  assert.equal(session.rows.at(-1).clear_translation, true);
  assert.equal(session.rows.at(-1).final, false);
  await session.finish();
  assert.equal(session.rows.at(-1).target_text, '');
  assert.deepEqual(session.errors, []);
});

test('a corrected percentage withdraws the translated draft until its replacement arrives', async () => {
  for (const [target, draft, update, final, oldText, newText] of [
    ['ko', 'The rate is 32%.', 'The rate is 32.3%.', 'The rate is 32.3% today.',
      '비율은 32%입니다.', '오늘 비율은 32.3%입니다.'],
    ['en', '비율은 32%입니다.', '비율은 32.3%입니다.', '오늘 비율은 32.3%입니다.',
      'The rate is 32%.', 'The rate is 32.3% today.']
  ]) {
    const stale = Promise.withResolvers(), replacement = Promise.withResolvers();
    const drafts = [draft, update, final], outputs = [oldText, stale.promise, replacement.promise];
    const session = replay({ target, transcribe: () => drafts.shift(), translate: () => outputs.shift() });
    await session.draft();
    assert.equal(session.rows.at(-1).target_text, oldText);
    await session.update();
    const done = session.flush();
    await settled();
    const waiting = session.rows.slice(-2);
    assert.deepEqual(waiting.map(row => row.source_text), [update, final]);
    assert.ok(waiting.every(row => row.clear_translation && !row.target_text && !row.final));
    stale.resolve(oldText);
    await settled();
    assert.equal(session.rows.at(-1), waiting[1]);
    replacement.resolve(newText);
    await done;
    assert.deepEqual(session.errors, []);
    assert.equal(session.rows.at(-1).target_text, newText);
    assert.ok(session.rows.at(-1).final && !session.rows.at(-1).clear_translation);
  }
});

test('a growing sentence keeps the displayed translation when its measurement is unchanged', async () => {
  const replacement = Promise.withResolvers();
  const drafts = ['The rate is 32%.', 'The rate is 32% today.', 'The rate is 32% today.'];
  let calls = 0;
  const session = replay({
    target: 'ko', transcribe: () => drafts.shift(),
    translate: () => ++calls === 1 ? '비율은 32%입니다.' : replacement.promise
  });
  await session.draft();
  await session.update();
  assert.equal(session.rows.at(-1).source_text, 'The rate is 32% today.');
  assert.ok(!session.rows.at(-1).target_text && !session.rows.at(-1).clear_translation);
  const done = session.flush();
  await settled();
  replacement.resolve('오늘 비율은 32%입니다.');
  await done;
  assert.deepEqual(session.errors, []);
  assert.equal(calls, 2);
  assert.equal(session.rows.at(-1).target_text, '오늘 비율은 32%입니다.');
  assert.equal(session.rows.at(-1).final, true);
});

function speakerTracker() {
  const sent = [], changes = [];
  const worker = {
    postMessage: data => sent.push(data.id),
    terminate() { this.closed = true; }
  };
  const tracker = trackSpeakers(worker, row => changes.push(row), () => changes.push('unavailable'));
  const respond = data => worker.onmessage({ data: { previewMs: 4000, ...data } });
  respond({ ready: true, minimum: 1300 });
  function turn(id, mode = 1) {
    tracker.analyze({ id, start: (id - 1) * 4000, end: id * 4000, mode, audio: new Float32Array(16) });
  }
  return { tracker, turn, respond, worker, changes, sent };
}

test('a conversation can wait for a separate tail without delaying a final', async () => {
  const {tracker, turn, respond, sent} = speakerTracker();
  turn(1, 0);
  respond({ id: 1, profile: {id: 'A'}, previewMs: 5300 });
  turn(2, 0);
  assert.deepEqual(sent, [1]);
  turn(2);
  assert.deepEqual(sent, [1, 2]);
  respond({ id: 2, profile: null });
  await tracker.finish();
});

test('speaker updates refine only the latest revision and never revive removed captions', async () => {
  const {tracker, turn, respond, changes} = speakerTracker();
  const row = {id: '1', type: 'caption', end_ms: 4000, target_text: '초안'};
  turn(1, 0);
  tracker.annotate(row);
  tracker.annotate({...row, target_text: '확정'});
  respond({id: 1, profile: {id: 'A'}});
  assert.deepEqual(changes, [{...row, target_text: '확정', speaker_profile: {id:'A'}}]);
  turn(1);
  tracker.annotate({type: 'remove', id:'1'});
  respond({id: 1, profile: {id: 'B'}});
  assert.equal(changes.length, 1);
  await tracker.finish();
});

test('a merged sentence has a label only when all its turns agree', async () => {
  const {tracker, turn, respond, changes} = speakerTracker();
  turn(1);
  turn(2, 0);
  respond({id: 1, profile: {id: 'A'}});
  const row = {id: '1', type: 'caption', end_ms: 8000};
  tracker.annotate(row);
  assert.equal(row.speaker_profile, undefined);
  respond({id: 2, profile: {id:'A'}});
  assert.equal(changes.at(-1).speaker_profile.id, 'A');
  turn(2);
  respond({id: 2, profile: {id:'B'}});
  assert.equal(changes.at(-1).speaker_profile, undefined);
  await tracker.finish();
});

test('speaker backlog or a worker failure disables only the labels', async () => {
  for (const crash of [true, false]) {
    const {tracker, turn, respond, worker, changes} = speakerTracker();
    if (crash) worker.postMessage = () => { throw Error('Worker failed'); };
    for (let id = 1; id <= 8; id++) turn(id);
    respond({id:1, profile:{id:'A'}});
    await tracker.finish();
    assert.equal(worker.closed, true);
    assert.deepEqual(changes, ['unavailable']);
  }
});

test('an empty draft clears stale amounts even when the mirror skipped a replacement', async () => {
  const pending = Promise.withResolvers();
  const drafts = ['The rate is 32%.', 'The rate is 32.3%.', 'The rate is 32.3% today.'];
  const outputs = ['비율은 32%입니다.', '비율은 32.3%입니다.', pending.promise];
  const s = replay({ target: 'ko', transcribe: () => drafts.shift(), translate: () => outputs.shift() });
  await s.draft();
  assert.equal(s.rows.at(-1).target_text, '비율은 32%입니다.');
  await s.update();
  assert.equal(s.rows.at(-1).target_text, '비율은 32.3%입니다.');
  const done = s.flush();
  await settled();
  const waiting = s.rows.at(-1);
  assert.ok(!waiting.target_text && waiting.clear_translation);
  pending.resolve('오늘 비율은 32.3%입니다.');
  await done;
  assert.deepEqual(s.errors, []);
  assert.equal(s.rows.at(-1).target_text, '오늘 비율은 32.3%입니다.');
});
