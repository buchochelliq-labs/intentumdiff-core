# Playground output sweep, intentumdiff-python 0.0.3b4 (2026-12-10)

Every language's built-in playground example (`GET /example/{lang}`) run through
`POST /diff` on `intentumdiff serve` from the released 0.0.3b4 wheel. 74 languages, 389 changes.

| Flag | Count | Meaning |
| --- | --- | --- |
| `nofacts` | 341 / 389 | neither side of the change carries `facts` (facts exist only on definition/container nodes) |
| `rawtype` | 190 | the description shows a raw grammar node type, e.g. `binary_operator(...)` |
| `label=type` | 36 | a node's label fell back to its node type, e.g. `assignment('assignment')` |
| `typechange` | 16 | a MODIFICATION between different node types, e.g. `binary_operator` -> `string` |
| `factflip` | 1 | a boolean fact flipped on an edit that does not change it (python `greet`: `has_computation` true -> false for `+` -> f-string) |

Also seen: an expression with no name of its own is labelled by its first identifier
(`binary_operator('name')`, `additive_expression('name')`); facts objects serialise ~50 keys, most `null`.

Reproduce: `intentumdiff serve --port 7234`, then `python3 sweep.py report.txt`.
`python-example-response.json` is the full `/diff` response for the python example.

## Second pass: line coverage and classification

`sweep_coverage.py` checks every edited line is covered by some reported change (`coverage.json`).
31 languages show uncovered lines, but most are closing braces realigned by the line diff, or uses
of a renamed parameter that the rename covers. Real findings:

- **Renames are inconsistent across languages.** `add(a, b)` -> `add(x, y)` is a Rename refactoring in
  clojure, dart, go, lua, python, r, ruby, scala and squirrel, but plain `Update identifier('a') -> identifier('x')`
  modifications in elixir, groovy and haskell. Haskell reports each rename twice (parameter and use).
- **Wrapping is under-reported.** HTML moving `<h1>`/`<p>` into new `<header>`/`<main>` reports only the
  two insertions, not that existing elements were wrapped.
- **Unnamed common rewrites.**
  - string concatenation -> interpolation: python, dart, groovy;
  - PowerShell inline params -> `param()` block: reported as delete+insert;
  - adding a parameter plus updating its call site in C: reported as separate inserts, including `Insert -> true('true')`, with no "Change signature".
- **Expression labels.** Haskell `++ "!"` is `Insert -> infix('name')`. Groovy's typed signature is `Insert -> formal_parameters(...)`.
