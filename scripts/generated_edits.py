#!/usr/bin/env python3
"""Make edits whose right answer is known, and check the engine's reviews of them (#401).

Every edit is one of two kinds:

* ``real``: one operator, literal, keyword or directive is swapped for a different one. The review
  must report a semantic change: never an empty or a style-only result.
* ``harmless``: spacing, a line break or an ordinary comment, where the language ignores them. The
  review must report no semantic change.

The answer comes from how the edit was made, never from the engine. Each edited file is first
checked outside the engine (``CHECKERS``); an edit that does not survive that is counted and
dropped. SQL and TypeScript have no such checker here, so an edit the engine's parser cannot read
is counted as ``not_read`` and is neither a pass nor a failure.

The same ``--seed`` gives the same edits. Needs no network and no AI model.

Exit status: 2 invalid input or a missing tool; 1 a failure that is not in ``known.json``; else 0.
"""
from __future__ import annotations

import argparse
import ast
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
import importlib.util
import json
from pathlib import Path
import random
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
FIXTURES = ROOT / 'tests/fixtures/generated_edits'
MAX_FILE_BYTES = 8192

_spec = importlib.util.spec_from_file_location('assess_languages', HERE / 'assess_languages.py')
assess = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(assess)

EXTENSIONS = {'c': '.c', 'go': '.go', 'python': '.py', 'sql': '.sql', 'typescript': '.ts', 'yaml': '.yaml'}

# --- Splitting a file into tokens ------------------------------------------------------------

_C_COMMENT = r'//[^\n]*|/\*.*?\*/'
_QUOTED = r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\''
_LEXERS = {
    'c': (_C_COMMENT, _QUOTED),
    'go': (_C_COMMENT, _QUOTED + r'|`[^`]*`'),
    'typescript': (_C_COMMENT, _QUOTED + r'|`(?:\\.|[^`\\])*`'),
    'python': (r'#[^\n]*', r'(?i:[rbfu]{0,2})(?:"""(?:\\.|[^\\])*?"""|\'\'\'(?:\\.|[^\\])*?\'\'\'|' + _QUOTED + ')'),
    'sql': (r'--[^\n]*|/\*.*?\*/', r"'(?:''|[^'])*'|\"[^\"]*\""),
    'yaml': (r'(?:(?<=\s)|^)#[^\n]*', _QUOTED),
}
_OPERATORS = r'===|!==|<<=|>>=|\.\.\.|\?\?|:=|<-|->|=>|\+\+|--|&&|\|\||[<>=!+\-*/%&|^]=|<>|<<|>>|::|[^\w\s]'


def tokens(language, text):
    """``[(kind, start, end)]`` covering all of ``text``."""
    comment, string = _LEXERS[language]
    pattern = re.compile(
        f'(?P<comment>{comment})|(?P<string>{string})|(?P<newline>\\n)|(?P<space>[^\\S\\n]+)'
        f'|(?P<number>\\d[\\w.]*)|(?P<word>\\w+)|(?P<operator>{_OPERATORS})', re.S | re.M)
    return [(m.lastgroup, m.start(), m.end()) for m in pattern.finditer(text)]


# --- Edits that must be reported -------------------------------------------------------------

def _both(*pairs):
    return {k: v for a, b in pairs for k, v in ((a, b), (b, a))}


_COMPARE = {**_both(('==', '!=')), '<': '<=', '<=': '<', '>': '>=', '>=': '>', '+': '-', '+=': '-='}
OPERATORS = {
    'c': {**_COMPARE, **_both(('&&', '||'))},
    'go': {**_COMPARE, **_both(('&&', '||'))},
    'python': _COMPARE,
    'sql': {'=': '<>', '<>': '=', '<': '<=', '<=': '<', '>': '>=', '>=': '>', '+': '-'},
    'typescript': {**_COMPARE, **_both(('&&', '||'), ('===', '!=='))},
    'yaml': {},
}
KEYWORDS = {
    'c': {**_both(('ifdef', 'ifndef'), ('break', 'continue'), ('struct', 'union')),
          'const': 'volatile', 'int': 'long', 'unsigned': 'signed', 'static': 'extern'},
    'go': {**_both(('break', 'continue'), ('true', 'false')), 'defer': 'go', 'go': 'defer',
           'int': 'int64', 'const': 'var'},
    'python': {**_both(('and', 'or'), ('True', 'False'), ('break', 'continue')),
               'int': 'float', 'str': 'bytes'},
    'sql': {**_both(('AND', 'OR'), ('TRUE', 'FALSE'), ('ASC', 'DESC'), ('MIN', 'MAX')),
            'LEFT': 'RIGHT', 'UNION': 'EXCEPT', 'INT': 'BIGINT', 'COUNT': 'SUM'},
    'typescript': {**_both(('true', 'false'), ('break', 'continue'), ('private', 'protected')),
                   'public': 'private', 'let': 'var', 'number': 'string', 'string': 'number'},
    'yaml': _both(('true', 'false')),
}
# Words whose removal, with the space after them, leaves a valid file that means something else.
REMOVABLE = {
    'c': {'static', 'const', 'extern'}, 'go': {'defer', 'go'}, 'python': {'not', 'await', 'async'},
    'sql': {'DISTINCT', 'NOT', 'ALL'}, 'typescript': {'readonly', 'private', 'protected', 'static', 'abstract', 'get', 'type', 'async', 'await',
                   'export'},
    'yaml': set(),
}
# (rule, pattern, group to replace, replacement). These sit in comments or need a whole line.
DIRECTIVES = {
    'c': [], 'sql': [], 'typescript': [],
    'go': [('build_tag', r'^//go:build .*?\b(linux|amd64)\b', 'windows')],
    'python': [('shebang', r'\A#!.*?\b(python3)$', 'python3.12')],
    'yaml': [('block_style', r': (\|)$', '>'), ('block_chomping', r': [|>](-)$', '+')],
}


def _edit(kind, rule, text, start, end, replacement):
    return {'kind': kind, 'rule': rule, 'offset': start, 'before': text[start:end], 'after': replacement,
            'new': text[:start] + replacement + text[end:]}


def real_edits(language, text):
    parts = tokens(language, text)
    for index, (kind, start, end) in enumerate(parts):
        token = text[start:end]
        if kind == 'operator' and token in OPERATORS[language]:
            yield _edit('real', 'operator', text, start, end, OPERATORS[language][token])
        elif kind == 'number' and token.isdigit():
            yield _edit('real', 'number', text, start, end, str(int(token) + 1))
        elif kind == 'string' and len(token) > 2 and token[-1] in '"\'' and token[-3:] not in ('"""', "'''"):
            yield _edit('real', 'string', text, start, end, token[:-1] + 'x' + token[-1])
        elif kind == 'word':
            if token in KEYWORDS[language]:
                yield _edit('real', 'keyword', text, start, end, KEYWORDS[language][token])
            following = parts[index + 1] if index + 1 < len(parts) else None
            if token in REMOVABLE[language] and following and following[0] == 'space':
                yield _edit('real', 'keyword_removed', text, start, following[2], '')
    for rule, pattern, replacement in DIRECTIVES[language]:
        for match in re.finditer(pattern, text, re.M):
            yield _edit('real', rule, text, match.start(1), match.end(1), replacement)
    if language == 'typescript':
        for match in re.finditer(r'(?<=\w)[?!](?=: )', text):
            yield _edit('real', 'optional_mark', text, match.start(), match.end(), '')
    if language == 'yaml':
        for match in re.finditer(r'(?<=: )[A-Za-z][\w-]*$', text, re.M):
            if match.group() not in ('true', 'false', 'null'):
                yield _edit('real', 'plain_text', text, match.end(), match.end(), 'x')


# --- Edits that must stay quiet --------------------------------------------------------------

LINE_COMMENT = {'c': '// note', 'go': '// note', 'python': '# note', 'sql': '-- note',
                'typescript': '// note', 'yaml': '# note'}


def harmless_edits(language, text):
    comment = LINE_COMMENT[language]
    parts = tokens(language, text)
    previous = None  # last token of the line that is not space
    for index, (kind, start, end) in enumerate(parts):
        line_start = text.rfind('\n', 0, start) + 1
        line = text[line_start:start]
        c_directive = language == 'c' and line.lstrip().startswith('#')
        if kind == 'newline':
            if not text[:start].endswith('\\'):
                yield _edit('harmless', 'blank_line', text, end, end, '\n')
                indent = re.match(r'[ \t]*', text[end:]).group()
                yield _edit('harmless', 'comment_line', text, end, end, f'{indent}{comment}\n')
                if previous and previous != 'comment':
                    yield _edit('harmless', 'trailing_comment', text, start, start, f'  {comment}')
                    yield _edit('harmless', 'trailing_space', text, start, start, '  ')
            previous = None
            continue
        if kind == 'space':
            if line.strip():
                yield _edit('harmless', 'wider_space', text, start, end, text[start:end] + '  ')
                if language in ('c', 'sql') and not c_directive:
                    yield _edit('harmless', 'line_break', text, start, end, '\n        ')
                    yield _edit('harmless', 'inline_comment', text, start, end, ' /* note */ ')
            continue
        if kind == 'operator' and text[start:end] == ',' and language != 'yaml' and not c_directive:
            following = parts[index + 1] if index + 1 < len(parts) else None
            if following and following[0] == 'space':
                yield _edit('harmless', 'line_break', text, start, following[2], ',\n        ')
        previous = kind


# --- Checking an edit without the engine -----------------------------------------------------

def _tool(command, text):
    return subprocess.run(command, input=text, text=True, encoding='utf-8', capture_output=True, timeout=20)


def _c_tokens(text):
    """What the compiler sees, or None when it rejects the file."""
    if _tool(['gcc', '-fsyntax-only', '-w', '-x', 'c', '-'], text).returncode:
        return None
    # Both sides of every conditional count, so its lines are compared as text.
    parts = [(k, text[a:b]) for k, a, b in tokens('c', text)]
    return [value for kind, value in parts if kind not in ('comment', 'newline', 'space')]


def _go_tokens(text):
    if _tool(['gofmt', '-e'], text).returncode:
        return None
    parts = [(k, text[a:b]) for k, a, b in tokens('go', text)]
    return [value for kind, value in parts
            if kind not in ('comment', 'newline', 'space') or value.startswith('//go:')]


def _python_tree(text):
    try:
        shebang = text.split('\n', 1)[0] if text.startswith('#!') else ''
        return shebang, ast.dump(ast.parse(text))
    except (SyntaxError, ValueError):
        return None


def _yaml_value(text):
    import yaml
    try:  # Every scalar as text: a decoded `!!binary` or date hides a change to how it is written.
        return [repr(value) for value in yaml.load_all(text, Loader=yaml.BaseLoader)]
    except yaml.YAMLError:
        return None


CHECKERS = {'c': _c_tokens, 'go': _go_tokens, 'python': _python_tree, 'yaml': _yaml_value}
TOOLS = {'c': 'gcc', 'go': 'gofmt'}


def valid(language, old, edit):
    """The edited file is valid, and differs from the old one exactly when the edit is real."""
    check = CHECKERS.get(language)
    if check is None:
        return True
    before, after = check(old), check(edit['new'])
    return before is not None and after is not None and (before != after) == (edit['kind'] == 'real')


# --- Choosing edits --------------------------------------------------------------------------

def choose(language, name, text, count, seed):
    """Up to ``count`` edits of each kind, spread over the rules. Depends only on the arguments."""
    chosen = []
    for kind, source in (('real', real_edits), ('harmless', harmless_edits)):
        rng = random.Random(f'{seed}:{language}:{name}:{kind}')
        by_rule = defaultdict(list)
        for edit in source(language, text):
            by_rule[edit['rule']].append(edit)
        for edits in by_rule.values():
            rng.shuffle(edits)
        picked = []
        while len(picked) < count and any(by_rule.values()):
            for rule in sorted(by_rule):
                if by_rule[rule] and len(picked) < count:
                    picked.append(by_rule[rule].pop())
        chosen.extend(picked)
    return chosen


def sources(language, repository):
    extension = EXTENSIONS[language]
    files = [FIXTURES / 'seeds' / f'sample{extension}']
    if repository:
        listed = subprocess.run(['git', 'ls-files', '-z', f'*{extension}'], cwd=ROOT, check=True,
                                capture_output=True, text=True).stdout.split('\0')
        files += [ROOT / item for item in sorted(filter(None, listed)) if ROOT / item not in files]
    seen = set()
    for path in files:
        raw = path.read_bytes()
        if len(raw) > MAX_FILE_BYTES or raw in seen or b'\r' in raw:
            continue
        seen.add(raw)
        try:
            yield path.relative_to(ROOT).as_posix(), raw.decode('utf-8')
        except UnicodeDecodeError:
            continue


# --- Judging the engine ----------------------------------------------------------------------

def judge(kind, row):
    """``passed``, ``missed``, ``false_alarm``, ``not_read`` or ``error``."""
    review = row.get('review')
    if row.get('explicit_fallback'):
        return 'not_read'
    if not isinstance(review, dict):
        return 'error'
    if review.get('is_fallback') or review.get('parse_errors') or review.get('completeness') == 'incomplete' \
            or (review.get('metadata') or {}).get('review_status') == 'not_reviewed':
        # An honest "cannot say". Still a miss if it also claims that nothing changed.
        return 'missed' if kind == 'real' and review.get('is_style_only') else 'not_read'
    reported = bool(review.get('has_semantic_changes')) and bool(review.get('changes'))
    if kind == 'real':
        return 'passed' if reported and not review.get('is_style_only') else 'missed'
    return 'false_alarm' if review.get('has_semantic_changes') else 'passed'


def cause(case, outcome):
    """One bug makes many failures. This names the bug: what was edited and what went wrong."""
    edit = case['edit']
    detail = ''
    if edit['kind'] == 'real' and edit['rule'] in ('operator', 'keyword', 'keyword_removed'):
        detail = f": {edit['before'].strip()} -> {edit['after'].strip() or 'nothing'}"
    return f"{case['language_id']} {edit['rule']}{detail} {outcome}"


def as_case(language, identity, old, edit):
    return {'id': identity, 'language_id': language, 'filename': f'sample{EXTENSIONS[language]}',
            'category': f"generated_{edit['kind']}", 'old': old, 'new': edit['new'], 'edit': edit,
            'expected': {'has_semantic_changes': edit['kind'] == 'real', 'is_style_only': None,
                         'changes_empty': None},
            'provenance': {'class': 'generated'}}


def run(language, cases, args):
    wanted = [{key: value for key, value in case.items() if key != 'edit'} for case in cases]
    group = assess.run_group(language, wanted, args)
    if group['worker_error']:
        raise RuntimeError(f"{language}: {group['worker_error'][:600]}")
    return [judge(case['edit']['kind'], row) for case, row in zip(cases, group['cases'])]


def without(case, dropped):
    """``case`` without the lines in ``dropped``, or None when that is not a valid pair."""
    edit = case['edit']
    lines = case['old'].splitlines(keepends=True)
    at = case['old'].count('\n', 0, edit['offset'])
    kept = ''.join(line for number, line in enumerate(lines) if number not in dropped)
    offset = edit['offset'] - sum(len(lines[number]) for number in dropped if number < at)
    new = _edit(edit['kind'], edit['rule'], kept, offset, offset + len(edit['before']), edit['after'])
    if new['before'] != edit['before'] or not valid(case['language_id'], kept, new):
        return None
    return as_case(case['language_id'], case['id'], kept, new)


def shrink(case, outcome, args, rounds=6):
    """Drop lines that the failure does not need. Every smaller pair is checked like the first."""
    def failing(pairs):
        found = [(dropped, smaller) for dropped, smaller in pairs if smaller]
        numbered = [{**smaller, 'id': f'shrink-{i}'} for i, (_, smaller) in enumerate(found)]
        results = run(case['language_id'], numbered, args) if numbered else []
        return [pair for pair, result in zip(found, results) if result == outcome]

    for _ in range(rounds):
        total = len(case['old'].splitlines())
        at = case['old'].count('\n', 0, case['edit']['offset'])
        free = [number for number in range(total) if number not in (at, at + 1)] or []
        blocks = []
        for size in dict.fromkeys((max(1, total // 3), max(1, total // 8), 1)):
            blocks += [frozenset(free[i:i + size]) for i in range(0, len(free), size)]
        droppable = failing([(block, without(case, block)) for block in dict.fromkeys(blocks)])
        if not droppable:
            break
        # Lines that can go one at a time can often go together.
        together = frozenset().union(*(dropped for dropped, _ in droppable))
        best = failing([(together, without(case, together))]) if len(droppable) > 1 else []
        case = min(best or droppable, key=lambda pair: len(pair[1]['old']))[1]
    return case


def replay_cases(folder):
    """Pairs saved by an earlier run."""
    for path in sorted(folder.glob('*.json')):
        saved = json.loads(path.read_text('utf-8'))
        yield as_case(saved['language_id'], path.stem, saved['old'], {**saved['edit'], 'new': saved['new']})


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--parsers', type=Path, required=True, help='staged parser components')
    parser.add_argument('--native-library', type=Path, help='engine library (default: the installed one)')
    parser.add_argument('--out', type=Path, required=True, help='folder for results.json and failures/')
    parser.add_argument('--languages', nargs='+', choices=sorted(EXTENSIONS), default=sorted(EXTENSIONS))
    parser.add_argument('--per-file', type=int, default=50, help='edits of each kind for every file')
    parser.add_argument('--repository', action='store_true', help='also edit the small files in this repository')
    parser.add_argument('--seed', default='1')
    parser.add_argument('--known', type=Path, default=FIXTURES / 'known.json')
    parser.add_argument('--replay', type=Path, help='run the pairs in this folder instead of making edits')
    parser.add_argument('--jobs', type=int, default=4)
    parser.add_argument('--timeout', type=int, default=900)
    args = parser.parse_args()
    args.review_only = True
    missing = [tool for language, tool in TOOLS.items() if language in args.languages and not shutil.which(tool)]
    if missing:
        parser.error(f"needed to check the edits, but not installed: {', '.join(missing)}")
    known = json.loads(args.known.read_text('utf-8'))

    cases, counts = defaultdict(list), {language: Counter() for language in args.languages}
    if args.replay:
        for case in replay_cases(args.replay):
            if case['language_id'] in args.languages:
                cases[case['language_id']].append(case)
                counts[case['language_id']].update(made=1, valid=1)
        if not cases:
            raise ValueError(f'{args.replay} holds no saved failure for these languages')
    else:
        with ThreadPoolExecutor(args.jobs) as pool:
            for language in args.languages:
                for name, text in sources(language, args.repository):
                    edits = choose(language, name, text, args.per_file, args.seed)
                    good = list(pool.map(lambda edit: valid(language, text, edit), edits))
                    counts[language].update(made=len(edits), valid=sum(good))
                    for edit, is_valid in zip(edits, good):
                        if is_valid:
                            identity = f"{language}:{name}:{edit['rule']}:{edit['offset']}"
                            cases[language].append(as_case(language, identity, text, edit))

    work = [(language, items[i::args.jobs]) for language, items in cases.items() for i in range(args.jobs)
            if items[i::args.jobs]]
    with ThreadPoolExecutor(args.jobs) as pool:
        outcomes = list(pool.map(lambda item: run(item[0], item[1], args), work))
    failures = defaultdict(list)
    for (language, items), results in zip(work, outcomes):
        for case, outcome in zip(items, results):
            counts[language][outcome] += 1
            if outcome in ('missed', 'false_alarm', 'error'):
                failures[cause(case, outcome)].append((len(case['old']), case['id'], case, outcome))

    folder = args.out / 'failures'
    folder.mkdir(parents=True, exist_ok=True)
    smallest = [(name, *min(group, key=lambda item: item[:2])[2:]) for name, group in sorted(failures.items())]
    with ThreadPoolExecutor(args.jobs) as pool:  # A known failure needs no smaller example.
        small = list(pool.map(lambda item: item[1] if item[2] == 'error' or item[0] in known
                              else shrink(item[1], item[2], args), smallest))
    for (name, original, outcome), case in zip(smallest, small):
        edit = {key: value for key, value in case['edit'].items() if key != 'new'}
        (folder / (re.sub(r'[^\w]+', '-', name).strip('-') + f'-{assess.sha(name.encode())[:6]}.json')).write_text(json.dumps(
            {'cause': name, 'outcome': outcome, 'count': len(failures[name]), 'found_in': original['id'],
             'language_id': case['language_id'], 'edit': edit, 'old': case['old'], 'new': case['new']},
            indent=2, ensure_ascii=False) + '\n', 'utf-8')

    new = sorted(set(failures) - set(known))
    report = {'schema_version': 1, 'seed': args.seed, 'languages': {k: dict(v) for k, v in counts.items()},
              'causes': {name: len(group) for name, group in sorted(failures.items())}, 'new_causes': new}
    (args.out / 'results.json').write_text(json.dumps(report, indent=2) + '\n', 'utf-8')
    columns = ('made', 'valid', 'passed', 'missed', 'false_alarm', 'not_read', 'error')
    print(f"{'language':<12}" + ''.join(f'{column:>13}' for column in columns))
    for language, count in counts.items():
        print(f'{language:<12}' + ''.join(f'{count[column]:>13}' for column in columns))
    for name, group in sorted(failures.items()):
        print(f"{'known' if name in known else 'NEW':<6}{len(group):>4}  {name}")
    unseen = sorted(name for name in set(known) - set(failures) if name.split()[0] in args.languages)
    if unseen:
        print('Known, but not seen in this run: ' + '; '.join(unseen))
    if not args.replay and not all(count['passed'] for count in counts.values()):
        print('A language has no passing edit, so this run checked nothing for it.')
        return 1
    return 1 if new else 0


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError) as error:
        print(f'error: {error}', file=sys.stderr)
        sys.exit(2)
