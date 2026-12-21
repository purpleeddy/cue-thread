export const speakers = ['아늑한 잎새', '선선한 블루베리']

export const examples = [
  [
    ['Can everyone see my screen?', '제 화면이 다들 보이시나요?'],
    ['Yes, we can see it.', '네, 잘 보여요.'],
    ['Let’s start with the new homepage.', '새 홈페이지부터 살펴볼게요.'],
  ],
  [
    ['Today we’ll explore how light travels.', '오늘은 빛이 어떻게 움직이는지 알아볼게요.'],
    ['Light travels in a straight line.', '빛은 직선으로 이동합니다.'],
    ['What happens when it hits a mirror?', '거울에 닿으면 어떻게 될까요?'],
  ],
  [
    ['We left just before sunrise.', '해가 뜨기 전에 출발했어요.'],
    ['The streets were still quiet.', '거리는 아직 조용했어요.'],
    ['Then we heard the first train.', '그때 첫차 소리가 들렸어요.'],
  ],
]

export const sources = [['en', 'ko', 'en'], ['ko', 'ko', 'ko'], ['en', 'en', 'en']]

export function speeches(n, target = 'ko', both = false) {
  return examples[n]
    .map(([en, ko], k) => {
      const source = sources[n][k]
      const original = both && source !== target ? `<p lang="${source}">${source === 'en' ? en : ko}</p>` : ''
      const other = n === 0 && k === 1
      const avatar = other ? 1 : 0
      const label = n === 0
        ? `<img src="./speaker-${avatar}.svg" alt="">${speakers[avatar]}`
        : `<b></b>${n === 1 ? '강의자' : '내레이션'}`
      return `<div class="speech ${other ? 'other' : ''}"><div><time>00:0${k * 4}</time>${label}<span>시스템 소리</span></div><strong lang="${target}">${target === 'en' ? en : ko}</strong>${original}</div>`
    })
    .join('')
}
