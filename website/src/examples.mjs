import { labels } from './labels.mjs'

export const examples = [
  [
    ['Can everyone see my screen?', '다들 제 화면이 보이시나요?'],
    ['Yes, we can see it.', '네, 잘 보여요.'],
    ['Let’s start with the new homepage.', '새 홈페이지부터 살펴볼게요.'],
  ],
  [
    ['Today we’ll explore how light travels.', '오늘은 빛이 어떻게 나아가는지 알아볼게요.'],
    ['Light travels in a straight line.', '빛은 직선으로 이동합니다.'],
    ['What happens when it hits a mirror?', '거울에 닿으면 어떻게 될까요?'],
  ],
  [
    ['We left just before sunrise.', '해가 뜨기 직전에 출발했어요.'],
    ['The streets were still quiet.', '거리는 아직 조용했어요.'],
    ['Then we heard the first train.', '그때 첫 기차 소리가 들렸어요.'],
  ],
]

export const sources = [
  ['en', 'ko', 'en'],
  ['ko', 'ko', 'ko'],
  ['en', 'en', 'en'],
]

export function speeches(n, target = 'ko', both = false, locale = 'ko') {
  const ui = labels[locale]
  return examples[n]
    .map(([en, ko], k) => {
      const source = sources[n][k]
      const original = both && source !== target ? `<p lang="${source}">${source === 'en' ? en : ko}</p>` : ''
      const other = n === 0 && k === 1
      const avatar = other ? 1 : 0
      const label =
        n === 0
          ? `<img src="./speaker-${avatar}.svg" alt="">${ui.speakers[avatar]}`
          : `<b></b>${n === 1 ? ui.lecturer : ui.narrator}`
      return `<div class="speech ${other ? 'other' : ''}"><div><time>00:0${k * 4}</time>${label}<span>${ui.audio}</span></div><strong lang="${target}">${target === 'en' ? en : ko}</strong>${original}</div>`
    })
    .join('')
}
