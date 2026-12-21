import { bilingualAvailable, latestTag } from './release.mjs'
import { examples, speeches } from './examples.mjs'
const find = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!
const all = (selector: string) => document.querySelectorAll<HTMLElement>(selector)
const reduced = matchMedia('(prefers-reduced-motion: reduce)')

function setupVersion() {
  const labels = all('[data-version]')
  let checked = -Infinity
  async function refresh() {
    if (document.hidden || performance.now() - checked < 60000) return
    checked = performance.now()
    const tag = await latestTag()
    const available = bilingualAvailable(tag)
    all('[data-stage]').forEach(el => {
      el.textContent = available ? 'Mac용 0.1.2 새 기능' : 'Mac용 0.1.2 미리보기'
    })
    find('[data-support]').textContent = tag && !available
      ? '현재 Mac 정식 버전은 영어를 한국어로 번역합니다. 양방향 번역은 0.1.2부터 지원합니다.'
      : 'Mac의 한영 양방향 번역은 0.1.2부터 지원합니다.'
    labels.forEach((label) => {
      label.textContent = label.classList.contains('version') && tag ? '정식 ' + tag : tag
      label.hidden = !tag
    })
  }
  void refresh()
  window.addEventListener('pageshow', refresh)
  document.addEventListener('visibilitychange', refresh)
  new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting) void refresh()
  }).observe(find('#download'))
}

function setupNav() {
  const menu = find('button.menu')
  function toggle(open: boolean) {
    menu.setAttribute('aria-expanded', String(open))
    find('#nav').classList.toggle('expanded', open)
  }
  menu.onclick = () => toggle(menu.getAttribute('aria-expanded') !== 'true')
  document.addEventListener('click', (e) => {
    if (!menu.contains(e.target as Node)) toggle(false)
  })
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
      toggle(false)
      menu.focus()
    }
  })
  const ua = navigator.userAgent
  const os =
    /Android|Mobile|iPhone|iPad|CrOS/.test(ua) || (navigator.maxTouchPoints > 1 && /Mac/.test(ua))
      ? null
      : /Mac/.test(ua)
        ? 'mac'
        : /Windows/.test(ua)
          ? 'win'
          : /Ubuntu/.test(ua)
            ? 'ubuntu'
            : null
  if (os) find(`[data-os="${os}"]`).classList.add('detected')
}

function setupFilm() {
  const dialog = find<HTMLDialogElement>('dialog')
  const video = find<HTMLVideoElement>('video')
  all('.watch').forEach(
    (button) =>
      (button.onclick = () => {
        if (find('.window.running')) find('.run').click()
        dialog.showModal()
        video.play().catch(() => {
          /* native controls remain available */
        })
      }),
  )
  dialog.addEventListener('close', () => video.pause())
  find('dialog button').onclick = () => dialog.close()
  dialog.addEventListener('click', (e) => {
    if (e.target === dialog) dialog.close()
  })
}

function setupExamples() {
  const sheet = find('.sheet')
  const tabs = all('[data-scene]')
  let scene = 0
  let line = 0
  const player = sheet ? null : timeline()
  function update() {
    tabs.forEach((el, n) => el.setAttribute('aria-pressed', String(scene === n)))
    if (player) return player(scene)
    const [en, ko] = examples[scene][line]
    find('.sheet span').textContent = en
    find('.sheet strong').textContent = ko
    find('.stepper span').textContent = `0${line + 1} / 03`
    if (!reduced.matches) {
      find('.sheet path').animate([{ strokeDashoffset: 260 }, { strokeDashoffset: 0 }], { duration: 550 })
      find('.sheet strong').animate(
        [
          { opacity: 0, transform: 'translateY(6px)' },
          { opacity: 1, transform: 'none' },
        ],
        { duration: 320, delay: 260, fill: 'backwards' },
      )
    }
  }
  tabs.forEach(
    (tab, n) =>
      (tab.onclick = () => {
        scene = n
        line = 0
        update()
      }),
  )
  if (sheet) {
    const advance = (d: number) => {
      line = (line + d + 3) % 3
      update()
    }
    find('.stepper button').onclick = () => advance(-1)
    sheet.onclick = find('.stepper button:last-child').onclick = () => advance(1)
  }
  update()
}

function timeline() {
  const run = find('.run')
  const seek = find<HTMLInputElement>('.transport input')
  const windowEl = find('.window')
  let pristine = true,
    playing = false,
    t = 10,
    start = 0,
    frame = 0
  function render() {
    seek.value = String(t)
    seek.style.setProperty('--progress', (t / 12) * 100 + '%')
    find('.transport time').textContent = '00:' + String(Math.floor(t)).padStart(2, '0')
    all('.speech').forEach((row, n) => {
      row.classList.toggle('unheard', t < n * 4)
      row.classList.toggle('pending', t < n * 4 + 1.1)
      row.classList.toggle('current', n === Math.min(2, Math.floor(t / 4)))
    })
  }
  function tick(now: number) {
    t = Math.min(12, Math.max(0, (now - start) / 1000))
    render()
    if (t === 12) setPlay(false)
    else frame = requestAnimationFrame(tick)
  }
  function setPlay(next: boolean) {
    playing = next
    cancelAnimationFrame(frame)
    windowEl.classList.toggle('running', playing)
    run.setAttribute('aria-label', playing ? '예시 일시정지' : '예시 재생')
    if (playing) {
      if (t >= 12) t = 0
      start = performance.now() - t * 1000
      frame = requestAnimationFrame(tick)
    }
  }
  run.onclick = () => {
    if (pristine) t = 0
    pristine = false
    setPlay(!playing)
  }
  seek.oninput = () => {
    pristine = false
    t = Number(seek.value)
    start = performance.now() - t * 1000
    render()
  }
  new IntersectionObserver((entries) => {
    if (!entries[0].isIntersecting) setPlay(false)
  }).observe(windowEl)
  const target = find<HTMLSelectElement>('.target')
  const both = find<HTMLInputElement>('.both')
  let scene = 0
  function repaint() {
    find('.lines').innerHTML = speeches(scene, target.value, both.checked)
    render()
  }
  target.onchange = both.onchange = repaint
  return (n: number) => {
    setPlay(false)
    pristine = true
    t = 10
    scene = n
    find('.source').textContent = ['한국어 + 영어', '한국어', '영어'][n]
    repaint()
  }
}

function setupSignal() {
  const btn = find('.motion')
  let paused = reduced.matches
  let change: ((paused: boolean) => void) | undefined
  function sync() {
    find('.hero').classList.toggle('frozen', paused)
    btn.setAttribute('aria-label', paused ? '애니메이션 재생' : '애니메이션 일시정지')
    change?.(paused)
  }
  btn.onclick = () => {
    paused = !paused
    sync()
  }
  reduced.onchange = () => {
    paused = reduced.matches
    sync()
  }
  sync()
  import('./threads')
    .then(({ start }) => {
      change = start(find<HTMLCanvasElement>('.space canvas'), paused)
    })
    .catch(() => {
      btn.hidden = true
    })
}

if (find('.cards')) {
  all('[data-view]').forEach(
    (btn) =>
      (btn.onclick = () => {
        const view = btn.dataset.view
        all('[data-view]').forEach((el) => el.setAttribute('aria-pressed', String(btn === el)))
        find('.cards').classList.toggle('mobile', view === 'mobile')
        document.querySelectorAll<HTMLImageElement>('[data-page]').forEach((img) => {
          img.src = `./${img.dataset.page}-${view}.webp`
        })
      }),
  )
} else {
  setupVersion()
  setupNav()
  setupFilm()
  setupExamples()
  if (find('.space')) setupSignal()
}
