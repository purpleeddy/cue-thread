"""Catch untranslated app copy without inspecting user-provided strings."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
UI = ROOT / 'ui'
HANGUL = re.compile('[가-힣]')


class TemplateCopy(HTMLParser):
    def __init__(self):
        super().__init__()
        self.copy = set()

    def handle_starttag(self, tag, attrs):
        for key, value in attrs:
            if key in ('aria-label', 'title', 'placeholder') and value:
                self.handle_data(value)

    def handle_data(self, data):
        if HANGUL.search(data):
            self.copy.add(data.strip())


class InterfaceCopy(unittest.TestCase):
    def test_comparison_figures_match_documented_samples(self):
        catalog = json.loads((ROOT / 'support/catalog.json').read_text())
        documentation = (ROOT / 'docs/design/MODEL_LAB.md').read_text()
        documentation = documentation.split('### 앱의 고정 표본 비교', 1)[1].split('\n### ', 1)[0]
        runtimes = {}
        checked = set()
        seen = set()
        for p in catalog['profiles']:
            for key, label in [('qwen', 'asr'), ('hy', 'translation')]:
                model = p[key]
                if model in seen:
                    continue
                seen.add(model)
                name = p[label].replace('-bit', '비트')
                component = catalog['components'][model]
                info = component['info']
                self.assertEqual(f"{info['family']} {info['variant']}", p[label])
                rows = [line for line in documentation.splitlines() if line.startswith(f'| {name} |')]
                self.assertEqual(len(rows), 1, model)
                if 'benchmark' not in info:
                    self.assertTrue(rows[0].startswith(f'| {name} | — | — |'), model)
                    self.assertNotIn('| 일치 |', rows[0], model)
                    continue
                benchmark = info['benchmark']
                runtime = benchmark['runtime_sha256']
                self.assertRegex(runtime, r'^[a-f0-9]{64}\Z', model)
                self.assertEqual(runtimes.setdefault(key, runtime), runtime, model)
                self.assertEqual(benchmark['reference'], 'speech-en-ko-v1' if key == 'qwen' else 'meeting-en-ko-v1')
                self.assertEqual(benchmark['environment'], 'Apple M4 Pro')
                self.assertEqual(benchmark['metric'], 'asr' if key == 'qwen' else 'mt')
                self.assertEqual(benchmark['totals'], [120, 60] if key == 'qwen' else [74, 56])
                a, b = benchmark['values']
                en, ko = benchmark['totals']
                values = f'{a:.2f}% | {b:.2f}%' if key == 'qwen' else f'{a:g}/{en} | {b:g}/{ko}'
                self.assertEqual(rows[0], f'| {name} | {values} | 일치 |', model)
                checked.add(model)
        self.assertEqual(seen, set(catalog['components']) - {'speaker'})
        self.assertEqual(checked, {key for key, component in catalog['components'].items()
                                   if 'benchmark' in component['info']})

    def test_portable_speech_comparisons_use_the_fixed_english_sample(self):
        catalog = json.loads((ROOT / 'support/catalog.json').read_text())
        portable = json.loads((ROOT / 'support/portable_catalog.json').read_text())
        recognizers = {p['qwen'] for p in catalog['profiles']}
        recognizers.difference_update(portable['exclude_recognizers'], portable['recognizers'])
        recognizers.update(p['qwen'] for p in portable['recognizers'].values())
        docs = (ROOT / 'docs/design/MODEL_LAB.md').read_text()
        table = docs.split('#### Windows·Ubuntu의 영어 고정 인식', 1)[1].split('\n#', 1)[0]
        rows = re.findall(r'^\| `([a-z0-9_]+)` \| [^|]+ \| (\d+/2,062|—) \| ([\d.]+%|—) \| ([^|]+) \|$', table, re.M)
        self.assertCountEqual([key for key, *_ in rows], sorted(recognizers))
        scores = portable.get('asr_benchmarks', {})
        self.assertEqual(set(scores), {key for key, count, *_ in rows if count != '—'})
        runtimes = set()
        for model, count, percentage, status in rows:
            if count == '—':
                self.assertEqual(percentage, '—')
                self.assertNotEqual(status, '일치')
                continue
            self.assertEqual(status, '일치')
            score = scores[model]
            expected = round(100 * int(count.split('/')[0]) / 2062, 2)
            self.assertEqual(percentage, f'{expected:.2f}%', model)
            self.assertEqual(score['values'], [expected], model)
            self.assertEqual(score['metric'], 'asr')
            self.assertEqual(score['reference'], 'speech-en-fixed-v1')
            self.assertEqual(score['totals'], [120])
            self.assertEqual(score['environment'], 'Apple M4 Pro CPU')
            self.assertRegex(score['runtime_sha256'], r'^[a-f0-9]{64}\Z', model)
            runtimes.add(score['runtime_sha256'])
        self.assertLessEqual(len(runtimes), 1)

    def test_english_catalog(self):
        source = (UI / 'locale.js').read_text()
        pairs = re.findall(r"""^  ["'](.+?)["']: ["'](.*)["'],?$""", source, re.M)
        translations = dict(pairs)
        self.assertEqual(len(pairs), len(translations), 'Duplicate translation keys')
        self.assertFalse([k for k, v in pairs if HANGUL.search(v)])
        template = TemplateCopy()
        template.feed((UI / 'index.html').read_text())
        for file in UI.glob('*.js'):
            for literal in re.findall(r"""uiText\(\s*['"]([^'"\n]+)['"]\s*\)""", file.read_text()):
                if HANGUL.search(literal):
                    template.copy.add(literal.strip())
        reasons = (ROOT / 'src/device/recommendation.rs').read_text()
        for literal in re.findall(r'"([^"\n]+)"', reasons):
            if HANGUL.search(literal) and '{' not in literal:
                template.copy.add(literal)
        models = json.loads((ROOT / 'support/catalog.json').read_text())
        for profile in models['profiles']:
            for key in ('name', 'description', 'detail'):
                if HANGUL.search(profile[key]):
                    template.copy.add(profile[key])
        self.assertEqual(sorted(template.copy - translations.keys()), [])
