import { readFileSync, existsSync, readdirSync } from 'node:fs'
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { render } from '../src/pages.mjs'
import { examples, speeches } from '../src/examples.mjs'

const html = readFileSync('dist/index.html', 'utf8')

test('Pages contains only Signal with project-relative resources', () => {
  assert.match(html, /class="signal"/)
  assert.deepEqual(
    readdirSync('dist').filter((n) => n.endsWith('.html')).sort(),
    ['en.html', 'index.html'],
  )
  assert.ok(existsSync('dist/.nojekyll'))
  assert.doesNotMatch(html, /시안 비교|localhost|127\.0\.0\.1|studio\.webp|listening\.webp|undefined/)
  for (const [, url] of html.matchAll(/(?:href|src|srcset|poster)="([^"]+)"/g)) {
    if (url.startsWith('#')) assert.ok(html.includes('id="' + url.slice(1) + '"'), url)
    else if (!url.startsWith('https://')) {
      assert.ok(url.startsWith('./'), url)
      assert.ok(existsSync('dist/' + url), url)
    }
  }
  assert.match(html, /https:\/\/purpleeddy\.github\.io\/cue-thread\/share.jpg/)
  assert.ok(existsSync('dist/share.jpg'))
})

test('Download links match README and packaged assets', () => {
  const readme = readFileSync('../README.md', 'utf8')
  const links = [...readme.matchAll(/^\[(?:mac|setup|zip|deb|sha)\]: (https:\/\/[^\s]+)/gm)]
  assert.equal(links.length, 5)
  for (const [, url] of links) assert.ok(html.includes('href="' + url + '"'), url)
  assert.equal(html.match(/releases\/latest\/download\//g).length, 5)
  assert.deepEqual(readFileSync('dist/meeting.mp4'), readFileSync('../docs/readme/meeting.mp4'))
})

test('All scenarios include bilingual cues and the initial example is static HTML', () => {
  assert.equal(examples.length, 3)
  assert.ok(html.includes(speeches(0, 'ko', true)))
  for (const [index, lines] of examples.entries()) {
    assert.equal(lines.length, 3)
    for (const [en, ko] of lines) {
      assert.ok(speeches(index, 'en').includes(en))
      assert.ok(speeches(index).includes(ko))
    }
  }
})

test('Drafts remain available in local preview', () => {
  for (const name of ['paper', 'signal', 'studio']) {
    const page = render(name)
    assert.ok(page.includes('href="./compare.html"'))
    assert.equal(page.match(/data-scene=/g).length, 3)
  }
})

import { bilingualAvailable, latestTag } from '../src/release.mjs'

test('Version follows the latest GitHub release without pinning downloads', async () => {
  assert.equal(html.match(/data-version/g).length, 2)
  for (const tag_name of ['v0.1.1', 'v12.10.3']) {
    const tag = await latestTag(async (url) => {
      assert.equal(url, 'https://api.github.com/repos/purpleeddy/cue-thread/releases/latest')
      return Response.json({ tag_name, draft: false, prerelease: false })
    })
    assert.equal(tag, tag_name)
    assert.ok(!html.includes(tag))
  }
})

test('No stale number on rate limit, network failure, drafts or unexpected tags', async () => {
  for (const response of [
    new Response(null, { status: 403 }),
    Response.json({ tag_name: 'v2.0.0', draft: true }),
    Response.json({ tag_name: 'v1.0.0', prerelease: true }),
    Response.json({ tag_name: '<b>bad</b>' }),
    new Response('invalid'),
  ])
    assert.equal(await latestTag(async () => response), '')
  assert.equal(
    await latestTag(async () => {
      throw new Error('offline')
    }),
    '',
  )
})

test('Only translated lines can show a second language', () => {
  for (const [index, counts] of [[0, [2, 1]], [1, [0, 3]], [2, [3, 0]]]) {
    for (const [i, target] of ['ko', 'en'].entries()) {
      const single = speeches(index, target)
      assert.doesNotMatch(single, /<p /)
      assert.equal(single.split('<strong lang="' + target + '">').length - 1, 3)
      const dual = speeches(index, target, true)
      assert.equal(dual.split('<p lang=').length - 1, counts[i])
      assert.ok(!dual.includes('<p lang="' + target + '">'))
    }
  }
})

test('Preview is gated by the stable release, including numeric patch versions', () => {
  for (const tag of ['', 'v0.1.1', 'v0.1.2-beta', 'v0.0.99']) assert.equal(bilingualAvailable(tag), false)
  for (const tag of ['v0.1.2','v0.1.10','v0.2.0','v1.0.0']) assert.equal(bilingualAvailable(tag), true)
  assert.match(html, /Mac용 0.1.2 미리보기/)
  assert.doesNotMatch(html, /영어·한국어 자동/)
})

test('Standalone brand artwork includes its colors', () => {
  const svg = readFileSync('dist/mark.svg', 'utf8')
  assert.doesNotMatch(svg, /var\(--mark/)
  assert.match(svg, /stop-color="#[a-f0-9]{6}"/i)
})

test('Labs identifies the private Mac build and explains audio consent separately from recording', () => {
  const labs = html.match(/<section id="labs"[^>]*>([\s\S]*?)<\/section>/)?.[1]
  assert.ok(labs)
  assert.match(html, /href="#labs"/)
  const intro = labs.split('<div class="labs-example">')[0]
  assert.match(intro, /실험실<span class="labs-platform">.*Mac 전용<\/span>/)
  assert.match(intro, /Mac 개인용 빌드 설치 방법/)
  assert.match(intro, /공개 설치 파일에는 포함되지 않습니다/)
  assert.match(labs, /ChatGPT를 구독 중이라면 Codex CLI에 로그인해/)
  assert.match(labs, /API 키 없이 구독 한도/)
  assert.match(labs, /실험실 → Codex Live/)
  assert.match(labs, /구독 중인 ChatGPT 계정으로 로그인/)
  assert.match(labs, /시스템 소리와 마이크 중 하나만 켜고, 마이크를 쓰려면 ‘계속 켬’/)
  assert.match(labs, /Windows와 Ubuntu에서는 Codex Live를 사용할 수 없습니다/)
  assert.match(labs, /시스템 소리 또는 마이크\)를 번역 언어와 함께 OpenAI로 보냅니다/)
  assert.match(labs, /Mac에 녹음 파일을 저장하지 않습니다/)
  assert.match(labs, /음성 전송은 계속됩니다/)
  assert.match(labs, /등록한 용어는 보내지 않습니다/)
  assert.match(labs, /번역 중지<\/dt><dd>음성 전송을 멈추고 마지막 번역이 끝나면 Mac에 설치한 모델로 전환합니다/)
  assert.doesNotMatch(labs, /releases\/latest\/download/)
})

test('Meeting captions and the speaker card share the current app nicknames and avatars', () => {
  for (const [id, name] of ['아늑한 잎새', '선선한 블루베리'].entries()) {
    const tag = new RegExp(`speaker-${id}[.]svg"[^>]*>${name}`)
    assert.match(html.split('class="people art"')[1].split('</div>')[0], tag)
    for (const target of ['ko', 'en']) assert.match(speeches(0, target, true), tag)
  }
  assert.doesNotMatch(html, /느긋한 고양이|다정한 곰|화자 [12]/)
  assert.ok(html.indexOf('id="demo"') < html.indexOf('class="story wrap block"'))
})

test('Published locales have stable addresses, localized cards and reciprocal links', () => {
  const base = 'https://purpleeddy.github.io/cue-thread/'
  for (const [lang, file, other, dest, card] of [
    ['ko', 'index.html', 'en', 'en.html', 'share.jpg'],
    ['en', 'en.html', 'ko', 'index.html', 'share-en.jpg'],
  ]) {
    const page = readFileSync('dist/' + file, 'utf8')
    assert.ok(page.includes(`<html lang="${lang}">`))
    assert.ok(page.includes(`rel="canonical" href="${base}${file}"`))
    assert.ok(page.includes(`hreflang="${other}" href="./${dest}"`))
    assert.ok(page.includes(`property="og:image" content="${base}${card}"`))
    assert.ok(existsSync('dist/' + card))
    assert.match(page, /class="both" checked/)
    assert.ok(page.includes(speeches(0, lang, true, lang)))
    assert.equal(page.match(/releases\/latest\/download\//g).length, 5)
    assert.doesNotMatch(page, /undefined|localhost/)
  }
})

test('English site localizes interface labels and explains Codex Live limits', () => {
  const en = readFileSync('dist/en.html', 'utf8')
  assert.match(html, /두 언어로 말해도,<br><em>번역은 한 언어로[.]/)
  assert.match(en, /Two languages spoken[.]<br><em>Translated into one[.]/)
  assert.doesNotMatch(en, /(?:alt|aria-label)="[^"]*[가-힣]/)
  assert.match(en, /Mac only/)
  assert.match(en, /Codex Live isn’t available on Windows or Ubuntu/)
  assert.doesNotMatch(html, /기기/)
  assert.doesNotMatch(en, /your device|on-device/i)
  assert.match(en, /Public downloads don’t include Codex Live/)
  assert.match(en, /Audio still goes to OpenAI/)
  assert.match(en, /Preview 0[.]1[.]2 for Mac/)
  assert.doesNotMatch(en, /location.replace/)
  assert.match(html, /location.replace/)
})

test('Download cards compare translation, saved content and separate Light model downloads', () => {
  for (const file of ['index.html', 'en.html']) {
    const page = readFileSync('dist/' + file, 'utf8')
    const cards = [...page.matchAll(/<article data-os="(\w+)">([\s\S]*?)<\/article>/g)]
    assert.deepEqual(cards.map(([, os]) => os), ['mac', 'win', 'ubuntu'])
    for (const [, os, card] of cards) {
      const mac = os === 'mac'
      assert.equal(card.includes('data-direction'), mac)
      assert.equal(card.match(/<dt>/g).length, 3)
      assert.match(card, /영어 → 한국어|English → Korean/)
      assert.match(card, mac ? /자막 \+ 녹음|Captions \+ audio/ : /자막만|Captions only/)
      assert.ok(card.includes(mac ? '2.36 GB' : '3.23 GB'))
      assert.match(card, /<small>[^<]+<\/small>/)
    }
  }
})
