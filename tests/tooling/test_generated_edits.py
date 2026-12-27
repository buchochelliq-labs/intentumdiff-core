"""The generator's own promises (#401): known answers, the same edits every time, honest verdicts."""
import importlib.util
import json
from pathlib import Path
import shutil

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('generated_edits', ROOT / 'scripts/generated_edits.py')
G = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(G)


def sample(language):
    return (G.FIXTURES / 'seeds' / f'sample{G.EXTENSIONS[language]}').read_text('utf-8')


def needs(language):
    if language in G.TOOLS and not shutil.which(G.TOOLS[language]):
        pytest.skip(f'{G.TOOLS[language]} is not installed')


@pytest.mark.parametrize('language', sorted(G.EXTENSIONS))
def test_tokens_cover_the_whole_file(language):
    text = sample(language)
    assert ''.join(text[start:end] for _, start, end in G.tokens(language, text)) == text


@pytest.mark.parametrize('language', sorted(G.EXTENSIONS))
def test_the_same_seed_gives_the_same_edits(language):
    text = sample(language)
    first = G.choose(language, 'a', text, 20, '1')
    assert first == G.choose(language, 'a', text, 20, '1')
    assert first != G.choose(language, 'a', text, 20, '2')
    assert {edit['kind'] for edit in first} == {'real', 'harmless'}


@pytest.mark.parametrize('language', sorted(G.CHECKERS))
def test_most_edits_survive_the_outside_check(language):
    needs(language)
    text = sample(language)
    edits = G.choose(language, 'a', text, 25, '1')
    assert sum(G.valid(language, text, edit) for edit in edits) > len(edits) * 0.8


def test_the_ifdef_fault_is_among_the_edits():
    edits = [edit for edit in G.real_edits('c', sample('c')) if edit['before'] == 'ifdef']
    assert edits and all(edit['after'] == 'ifndef' for edit in edits)


@pytest.mark.parametrize('kind, old, new', [
    ('real', 'x = 1\n', 'x = (1)\n'),       # same tree, so not a real edit
    ('real', 'x = 1\n', 'x = = 1\n'),       # invalid
    ('harmless', 'x = 1\n', 'x = 2\n'),
])
def test_an_edit_that_breaks_its_promise_is_dropped(kind, old, new):
    assert not G.valid('python', old, {'kind': kind, 'new': new})


@pytest.mark.parametrize('text, kept', [
    ("x = 'a # b'\n", "'a # b'"),
    ('x = """a\n# b"""\n', '"""a\n# b"""'),
])
def test_a_comment_mark_inside_a_string_is_text(text, kept):
    assert ('string', kept) in [(kind, text[a:b]) for kind, a, b in G.tokens('python', text)]


CHANGED = {'has_semantic_changes': True, 'is_style_only': False, 'changes': [{}], 'completeness': 'complete'}
QUIET = {'has_semantic_changes': False, 'is_style_only': True, 'changes': [], 'completeness': 'equivalent'}


@pytest.mark.parametrize('kind, row, verdict', [
    ('real', {'review': CHANGED}, 'passed'),
    ('real', {'review': QUIET}, 'missed'),
    ('real', {'review': {**CHANGED, 'changes': []}}, 'missed'),
    ('harmless', {'review': QUIET}, 'passed'),
    ('harmless', {'review': CHANGED}, 'false_alarm'),
    ('real', {'review': {**CHANGED, 'is_fallback': True}}, 'not_read'),
    ('real', {'review': {**QUIET, 'is_fallback': True}}, 'missed'),
    ('harmless', {'review': {**CHANGED, 'parse_errors': ['x']}}, 'not_read'),
    ('real', {'review': None, 'explicit_fallback': {'fallback': 'x'}}, 'not_read'),
    ('real', {'review': None}, 'error'),
])
def test_verdicts(kind, row, verdict):
    assert G.judge(kind, row) == verdict


def test_shrinking_keeps_the_failure_and_the_edited_line(monkeypatch):
    old = ''.join(f'a{i} = {i}\n' for i in range(12))
    edit = next(e for e in G.real_edits('python', old) if e['before'] == '7')
    monkeypatch.setattr(G, 'run', lambda language, cases, args:
                        ['missed' if 'a2 = 2' in case['old'] else 'passed' for case in cases])
    small = G.shrink(G.as_case('python', 'x', old, edit), 'missed', None)
    assert small['old'] == 'a2 = 2\na7 = 7\na8 = 8\n'
    assert small['new'] == 'a2 = 2\na7 = 8\na8 = 8\n'


def test_a_saved_failure_replays_as_the_same_pair(tmp_path):
    edit = next(G.real_edits('python', 'x = 1\n'))
    saved = {'language_id': 'python', 'old': 'x = 1\n', 'new': edit['new'],
             'edit': {key: value for key, value in edit.items() if key != 'new'}}
    (tmp_path / 'one.json').write_text(json.dumps(saved), 'utf-8')
    case, = G.replay_cases(tmp_path)
    assert case == G.as_case('python', 'one', 'x = 1\n', edit)


def test_every_known_failure_has_a_reason():
    known = json.loads((G.FIXTURES / 'known.json').read_text('utf-8'))
    assert all(reason and name.split()[0] in G.EXTENSIONS for name, reason in known.items())
