import { copyFileSync, readFileSync, writeFileSync } from 'node:fs'
for (const path of ['readme/meeting.mp4', 'guide/playback.png', 'guide/models.png']) {
  copyFileSync('../docs/' + path, 'public/' + path.split('/')[1])
}
const ui = readFileSync('../ui/index.html', 'utf8')
// The standalone SVG cannot inherit the app's CSS custom properties.
const tokens = readFileSync('../ui/tokens.css', 'utf8')
const colors = new Map([...tokens.matchAll(/(--mark-[\w-]+):\s*(#[\da-f]+);/gi)].map(([, name, color]) => [name, color]))
const defs = ui.slice(ui.indexOf('<defs>'), ui.indexOf('</defs>') + 7).replace(/var\((--mark-[\w-]+)\)/g, (_, name) => {
  if (!colors.has(name)) throw new Error('Missing brand color ' + name)
  return colors.get(name)
})
writeFileSync(
  'public/mark.svg',
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="42 41 181 174">' + defs + '<use href="#cue-mark"/></svg>',
)
const fonts = readFileSync('node_modules/@fontsource/geist/LICENSE', 'utf8')
writeFileSync(
  'public/licenses.txt',
  [
    'CueThread · https://github.com/purpleeddy/cue-thread',
    'Licensed under Apache-2.0',
    readFileSync('../LICENSE', 'utf8'),
    'Meeting video and still · LWyatt (WMF), February 2023 Wikimedia Enterprise API community conversation meeting',
    'https://commons.wikimedia.org/wiki/File:February_2023_Wikimedia_Enterprise_API_community_conversation_meeting.webm',
    'Excerpted and rearranged with CueThread captions. Poster extracted from the resulting video.',
    'CC BY-SA 4.0 · https://creativecommons.org/licenses/by-sa/4.0/',
    'https://github.com/purpleeddy/cue-thread/blob/main/docs/third-party-notices.md',
    'Speaker illustrations · Clay by DiceBear · https://www.dicebear.com/styles/clay/ · CC0 1.0',
    'Three.js',
    readFileSync('node_modules/three/LICENSE', 'utf8'),
    'Pretendard Variable · Copyright (c) 2021 Kil Hyung-jin, with Reserved Font Name Pretendard.',
    'https://github.com/orioncactus/pretendard',
    fonts,
  ].join('\n\n'),
)
const avatars = readFileSync('../ui/speaker-avatars.svg', 'utf8')
for (const n of [0, 1]) {
  const svg = avatars
    .replace(/<svg [^>]*>/, '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">')
    .replace('</svg>', `<use href="#cue-speaker-${n}"/></svg>`)
  writeFileSync(`public/speaker-${n}.svg`, svg)
}

// Ship only the upstream Unicode ranges used in the site's static and interactive copy.
const alphabet = new Set([...['pages.mjs', 'labels.mjs', 'copy.mjs', 'examples.mjs', 'main.ts', 'style.css']
  .map(file => readFileSync('src/' + file, 'utf8')).join('')].map(char => char.codePointAt(0)))
const fontDir = 'pretendard/dist/web/variable/'
const css = readFileSync('node_modules/' + fontDir + 'pretendardvariable-dynamic-subset.css', 'utf8')
const faces = css.match(/@font-face\s*\{[^}]+\}/g).filter(face => {
  const ranges = face.match(/unicode-range:\s*([^;]+)/i)[1]
  return ranges.split(',').some(range => {
    const [start, end = start] = range.trim().slice(2).split('-').map(hex => parseInt(hex, 16))
    for (const point of alphabet) if (point >= start && point <= end) return true
    return false
  })
})
writeFileSync('src/fonts.generated.css', faces.join('\n').replaceAll('url(./', 'url(../node_modules/' + fontDir))
