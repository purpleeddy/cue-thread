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
        models = json.loads((ROOT / 'support/catalog.json').read_text())
        for profile in models['profiles']:
            for key in ('name', 'description', 'detail'):
                if HANGUL.search(profile[key]):
                    template.copy.add(profile[key])
        self.assertEqual(sorted(template.copy - translations.keys()), [])
