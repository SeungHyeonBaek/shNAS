#!/usr/bin/env python3
"""Every message of the Android app exists in English and Korean."""
import re, sys, xml.etree.ElementTree as xml
from pathlib import Path

MAIN = Path(__file__).resolve().parents[1] / 'android/app/src/main'


def names(folder):
    root = xml.parse(MAIN / f'res/{folder}/strings.xml').getroot()
    return {(item.tag, item.get('name')): sorted(set(re.findall(r'%\d\$[sd]', ''.join(item.itertext()))))
            for item in root if item.get('translatable') != 'false'}


problems = []
english, korean = names('values'), names('values-ko')
for key in sorted(english.keys() | korean.keys()):
    if english.get(key) != korean.get(key):
        problems.append(f'{key[1]}: missing in one language, or different placeholders')
used = set()
for file in sorted(MAIN.glob('java/**/*.java')):
    text = file.read_text()
    used |= set(re.findall(r'R\.(?:string|plurals)\.(\w+)', text))
    for number, line in enumerate(text.splitlines(), 1):
        # The script for the web page carries both languages: L('한국어','English').
        if re.search('[가-힣]', re.sub(r"L\((['`])(?:(?!\1).)*\1,(['`])(?:(?!\2)[^가-힣])+\2\)", '', line)):
            problems.append(f'{file.name}:{number}: Korean text outside the language files')
manifest = (MAIN / 'AndroidManifest.xml').read_text()
for _, name in english:
    if name not in used and f'@string/{name}' not in manifest:
        problems.append(f'{name}: not used')
print('\n'.join(problems) or f'{len(english)} messages in both languages')
sys.exit(bool(problems))
