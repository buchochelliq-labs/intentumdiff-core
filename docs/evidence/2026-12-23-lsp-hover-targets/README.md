# Language-server hover targets, measured against real servers

**Date:** 2026-12-23

No test in the estate runs a real language server; every one uses a fake. This is the first
measurement with real ones: `pylsp` (python-lsp-server), `gopls` and `rust-analyzer`, on the
playground examples for Python, Go and Rust (`measure.py`).

## Finding

The hover-target walk looked for `function_name`, `class_name`, `variable_name` and
`method_name` leaves. No current parser emits those types, so a function or class was never
asked about. Only parameters and a few declaration forms were.

| Language | Targets before | Answered before | Targets after | Answered after |
|---|---|---|---|---|
| Python | 4 | 0 | 9 | 5 |
| Go | 0 | 0 | 5 | 5 |
| Rust | 2 | 1 | 5 | 5 |

"Before" is `before.json`, "after" is `after.json`. The Rust "1 of 2" before was one answer and
one timeout while the server was still indexing; both parameters answer once it is warm.

Python's four unanswered targets after the change are parameter declarations, which `pylsp`
does not describe on hover. That is the server's behaviour, not a target error.

## The change

Function, type and parameter declarations are recognised through the canonical vocabulary
(`intentumdiff_ast::categorize`), so `function_definition`, `function_declaration`,
`function_item` and `method_declaration` are one rule. A function or type is hovered at the
name it holds directly: a Go method `func (s *Server) Run()` holds its receiver deeper, and a
depth-first search would have described the receiver as the method.

A `type_identifier` counts as the name only on a type declaration, and only when no plain name
is present. On a function it is the return type (Java `String message()`), so it is never taken
as the function's name. Where a grammar holds the function name inside a declarator (C, C++),
the function gets no target rather than a wrong one.

## What this does not change

Enrichment still runs only under `intentumdiff index --lsp`, and nothing in the diff path reads
`type_info`. Better targets are a precondition for using language servers in diffs, not the use
itself.

## Also observed, not acted on

- For the same files the servers returned document symbols (Python 7, Go 3, Rust 3) and
  reference counts. Nothing requests these today.
- Starting a server took up to 3.2 s; the hover requests took under 0.4 s per file.
- `typescript-language-server` did not start here (it rejected the installed TypeScript
  version), so TypeScript and JavaScript are not measured.

## Checks

`cargo test --locked --release` with every component staged: 850 passed, 0 failed.
