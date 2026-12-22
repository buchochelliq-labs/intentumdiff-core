# `construct_kind` fact from the canonical AST (2026-12-22)

Step 3 of the `intentumdiff-ast` experiment. Step 1 measured what the vocabulary covers
([coverage audit](../2026-12-22-canonical-ast-coverage/README.md)); step 2 extended it
(intentumdiff-ast#11). This step uses it: each change's own old and new node gains a
`construct_kind` fact, the node's canonical category.

Same method as the [playground sweep](../2026-12-22-playground-output-sweep/README.md): every
language's built-in playground example through `POST /diff` on `intentumdiff serve`, on
intentumdiff-python built against this branch. 75 languages, 326 changes.

## Result

| | Before | After |
| --- | --- | --- |
| Changes with no facts on either side | 276 | 122 |
| Changes that carry `construct_kind` | 0 | 202 |
| - where it is the only fact | | 154 |
| - beside other facts | | 48 |
| Languages where every change is named | | 28 |
| Languages where some are | | 29 |
| Languages where none is | | 18 |

Kinds reported: function 41, identifier 34, literal 23, key_value 17, assignment 14, element 13,
call 12, clause 9, parameter 6, import 6, binary_operation 5, attribute 5, paragraph 4,
mapping 3, type 2, section 2, class 2, conditional 1, return 1, code_block 1, try 1.

`report.txt` lists every change with its node type, kind and description.

## What this does and does not show

- **Nothing reads the fact yet.** Descriptions, grouping and guardrail output are unchanged by
  this step; the sweep's descriptions are the same as before it. The gain so far is that a host
  or a rule can ask "is this a call?" in one vocabulary instead of per-language node types.
- **161 descriptions still show a grammar node type** (`Insert -> preproc_include(...)`).
  104 of those changes now carry a kind, so a description could name the kind instead. That is
  the next step that would be visible to a user; it is not done here.
- **The sweep found a wrong mapping.** Elixir's `do_block -> keywords` rewrite was named `try`:
  the vocabulary mapped `do_block` to `TryBlock`. Fixed at the source in intentumdiff-ast#12,
  which this branch pins; `report.txt` shows the output before that fix, so with it the
  figures above are one lower (201 named, 123 with no facts).
- **A grammar's truth can still mislead.** Elixir's `def` is a `call` node, so
  `Insert -> def('multiply')` is kind `call`, not `function`. Correct for the grammar, unhelpful
  for a reader; it needs a language-scoped rule in the vocabulary.

## Still unnamed

124 changes. The most common node types: `text_line` (generic), `sas_statement`,
`ps_statement`, `instruction` (asm, wat, wast), `term` (sql), `property_value` (css, scss),
`signature` (wat, wast, abap), `list_lit` (clojure), `property` (vue). The 18 languages with no
named change: abap, asciidoc, asm, cmake, dax, delphi, dockerfile, generic, gitignore, gomod,
graphql, m, make, ocaml, po, proto, reasonml, sas.

## Reproduce

`intentumdiff serve --port 7235`, then `python3 sweep.py`.
