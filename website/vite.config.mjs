import { defineConfig } from 'vite'
import { copyFileSync, writeFileSync } from 'node:fs'
import { render } from './src/pages.mjs'

// Pages publishes only the product. Other concepts are local review material.
export default defineConfig(({ mode, command }) => {
  const release = command === 'build' && mode !== 'concepts'
  return {
    base: './',
    plugins: [
      {
        name: 'cue-pages',
        transformIndexHtml: {
          order: 'pre',
          handler(_, ctx) {
            const page = ctx.filename.split('/').pop().split('.')[0]
            return render(page, release)
          },
        },
        writeBundle({ dir }) {
          if (!release) return
          for (const name of [
            'mark.svg',
            'speaker-0.svg',
            'speaker-1.svg',
            'meeting.mp4',
            'meeting.webp',
            'models.png',
            'playback.png',
            'threads-390.webp',
            'threads-800.webp',
            'threads-1440.webp',
            'share.jpg',
            'share-en.jpg',
            'licenses.txt',
          ]) {
            copyFileSync('public/' + name, dir + '/' + name)
          }
          writeFileSync(dir + '/.nojekyll', '')
        },
      },
    ],
    build: {
      copyPublicDir: !release,
      outDir: release ? 'dist' : 'concepts',
      rollupOptions: {
        input: release
          ? ['index.html', 'en.html']
          : ['index.html', 'en.html', 'signal.html', 'compare.html', 'paper.html', 'studio.html'],
      },
      chunkSizeWarningLimit: 650,
    },
  }
})
