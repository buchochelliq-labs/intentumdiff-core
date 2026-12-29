"""Python itself judges the pairs that the engine's equivalence tests rely on.

`python_ast_pairs.json` says for each pair of programs whether they mean the same. The engine test
(`dropped_token_source_tests.rs`) trusts that verdict, so it must come from an independent judge.
"""
import ast
import json
from pathlib import Path

PAIRS = Path(__file__).resolve().parents[2] / "crates/rust-core-host/src/python_ast_pairs.json"


def meaning(source: str) -> str:
    tree = ast.parse(source)
    for node in ast.walk(tree):
        if isinstance(node, ast.Constant):
            node.kind = None  # u"a" is "a": the prefix is kept, but no program can see it
    return ast.dump(tree)


def test_every_verdict_is_pythons_own() -> None:
    pairs = json.loads(PAIRS.read_text(encoding="utf-8"))
    wrong = [p for p in pairs if (meaning(p["old"]) == meaning(p["new"])) != p["same"]]
    assert not wrong
    assert all(p["same"] for p in pairs if p.get("layout"))
    assert sum(not p["same"] for p in pairs) > 200
    assert sum(p.get("layout", False) for p in pairs) > 10
