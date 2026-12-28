#!/usr/bin/env python3
"""Write the support level of each language from the published scorecard (#385).

The levels say how far a language has been measured, on cases from other projects. They are derived
here and nowhere else: `--check`, run by the tooling tests, fails when a file was edited by hand or
the scorecard is newer. docs/LANGUAGE_SUPPORT.md explains the levels.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
SCORECARD = 'docs/evidence/2026-12-28-external-scorecard'
DATA = 'crates/rust-core-host/src/language_support.json'
PAGE = 'docs/LANGUAGE_SUPPORT.md'
START, END = '<!-- language-support:start -->', '<!-- language-support:end -->'
# Fewer cases than this say little about the next edit.
ENOUGH = 10
KINDS = ('real_changes', 'harmless_edits', 'files_read')


def counts(cases):
    """language -> kind -> [passed, executed], on external cases that the parser supports."""
    result = {}
    for case in cases:
        if case['class'] == 'handwritten_regression' or case['status'] in ('unsupported', 'blocked'):
            continue
        kind = ('files_read' if case['lane'] == 'parser_fidelity'
                else 'real_changes' if case['behavior_claim'] == 'changed' else 'harmless_edits')
        row = result.setdefault(case['language_id'], {k: [0, 0] for k in KINDS})[kind]
        row[0] += case['status'] == 'passed'
        row[1] += 1
    return result


def level(row):
    real, harmless = row['real_changes'], row['harmless_edits']
    enough = min(real[1], harmless[1]) >= ENOUGH
    return 'measured' if enough and real[0] == real[1] else 'limited'


def build(root):
    cases = json.loads((root / SCORECARD / 'results.json').read_bytes())['cases']
    registered = {p['plugin_id'] if isinstance(p, dict) else p for p in json.loads(
        (root / 'tests/fixtures/external/inventory.json').read_bytes())['parsers']}
    languages = {name: {'level': level(row), **row} for name, row in sorted(counts(cases).items())}
    data = {'scorecard': SCORECARD, 'languages': languages}
    text = '{\n "scorecard": %s,\n "languages": {\n%s\n }\n}\n' % (
        json.dumps(SCORECARD), ',\n'.join(f'  {json.dumps(k)}: {json.dumps(v)}' for k, v in languages.items()))
    assert json.loads(text) == data
    names = {lvl: [k for k, v in languages.items() if v['level'] == lvl] for lvl in ('measured', 'limited')}
    rest = sorted(registered - set(languages))
    listed = lambda items: ', '.join(f'`{i}`' for i in items)
    total = len(registered | set(languages))
    readme = (f'Of {total} languages, {len(names["measured"])} are `measured`, {len(names["limited"])} have `limited` '
              f'measurements and {len(rest)} are `unmeasured`.')
    table = '\n'.join(f'| `{k}` | {v["level"]} | ' + ' | '.join(
        f'{v[kind][0]} of {v[kind][1]}' if v[kind][1] else 'none' for kind in KINDS) + ' |' for k, v in languages.items())
    page = (f'{readme}\n\n| Language | Level | Real changes found | Harmless edits left alone | Files read correctly |\n'
            f'|---|---|---:|---:|---:|\n{table}\n\n**Unmeasured:** {listed(rest)}.')
    return text, readme, page


def between(text, body):
    head, rest = text.split(START, 1)
    return head + START + '\n' + body + '\n' + END + rest.split(END, 1)[1]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='fail when a file is not what the scorecard gives')
    parser.add_argument('--root', type=Path, default=ROOT)
    args = parser.parse_args(argv)
    data, readme, page = build(args.root)
    files = {DATA: data}
    for name, body in (('README.md', readme), (PAGE, page)):
        files[name] = between((args.root / name).read_text(encoding='utf-8'), body)
    stale = [name for name, text in files.items()
             if not (args.root / name).exists() or (args.root / name).read_text(encoding='utf-8') != text]
    if args.check:
        if stale:
            print('not what the scorecard gives, run scripts/language_support.py:', ', '.join(stale))
        return 1 if stale else 0
    for name in stale:
        (args.root / name).write_text(files[name], encoding='utf-8')
    print('written:', ', '.join(stale) or 'nothing')
    return 0


if __name__ == '__main__':
    sys.exit(main())
