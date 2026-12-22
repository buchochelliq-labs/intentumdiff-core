# Playground output sweep, core 9e711b0 (2026-12-22)

A re-run of the [2026-12-10 sweep](../2026-12-10-playground-output-sweep/README.md): every language's
built-in playground example (`GET /example/{lang}`) through `POST /diff` on `intentumdiff serve`.
The build is intentumdiff-python at core `9e711b0` (core #369) and registry `eb878ef` (registry #32),
provisioned with `scripts/provision_build_inputs.py --from-parser-artifacts` in the Python repo.
75 languages, 326 changes.

| Flag | 0.0.3b4 (2026-12-10) | This run | Meaning |
| --- | --- | --- | --- |
| changes | 389 | 326 | reported changes over all examples; fewer, because one edit is no longer reported several times |
| `nofacts` | 341 | 276 | neither side of the change carries `facts` |
| `rawtype` | 190 | 161 | the description shows a raw grammar node type |
| `label=type` | 36 | 24 | flagged by the script as a label equal to its node type |
| `typechange` | 16 | 20 | a MODIFICATION between different node types |
| `factflip` | 1 | 1 | a boolean fact flipped on an edit that does not change it |

`typechange` rose because rewrites that were a delete plus an insert are now one named update between
two node types (`Change declaration keyword var -> const`, `Move parameters into a param block`).
All 20 are named rewrites; none is a bare cross-type `Update`.

Reproduce: `intentumdiff serve --port 7234`, then
`python3 ../2026-12-10-playground-output-sweep/sweep.py report.txt`.

## December findings, by status

| Finding | Status |
| --- | --- |
| A rename reported two or three times (java, scala, squirrel, dart, haskell); a plain update in elixir and groovy | Fixed. Each is one `Rename variable 'a' -> 'x'`. |
| Concatenation -> interpolation or a format call unnamed (15 languages) | Fixed where the parser shows the interpolation: `Replace string concatenation with interpolation` / `... with a format call`. |
| Block body -> expression body unnamed (dart, elixir, kotlin, r) | Fixed: `Convert block body to expression body`. |
| javascript `var` -> `const` a delete plus an insert; function -> arrow a bare cross-type update | Fixed: `Change declaration keyword var -> const`, `Convert function to arrow function`. |
| powershell inline parameters -> `param()` a delete plus an insert | Fixed: `Move parameters into a param block`. |
| html wrapping existing elements reported as two insertions | Fixed: `Wrap element('h1') in element('header')`. |
| Value updates without their key (yaml, xml, toml, ocaml, reasonml, scss) | Fixed: the key, element or binding is named. |
| groovy typed signature `Insert -> formal_parameters(...)` | Fixed: `Add type annotation 'String' to formal_parameter('String name')`, `Add return type 'int' to method_declaration('add')`. |
| Whole-clause updates repeating their sub-updates (sql, tsql, hcl, puppet) | Fixed for sql, hcl and puppet. Open for tsql in this run (below). |

## Still open

- **Facts.** 276 of 326 changes carry no facts on either side. Facts exist only on definition and
  container nodes, so an edit inside a body has none. This is the largest remaining gap and the
  subject of the `intentumdiff-ast` experiment.
- **c.** Adding a parameter and updating its call site is `Update signature` plus
  `Insert -> true('true') in call_expression(...)`; there is no single "change signature" record.
  The signature update also flips `has_computation`.
- **haskell.** `Insert -> infix('name ++ "!"')` names the expression by its grammar term.
- **r.** `Insert -> arguments('(paste0("Hello, ", name, "!\n"))')` reports the argument list, not the call.
- **clojure.** A function given a second arity reports two `Insert -> list_lit(...)` records.
- **tsql.** `Update select_clause(...)` is reported alongside one `Update select_item(...)` per
  changed column, and the added column has no record of its own. Fixed after this run, in the
  same pull request (see `CHANGELOG.md`); `report.txt` shows the output before the fix.
- **kotlin.** A rename inside a signature is a whole-`signature` text update, not a `Rename`.
- **groovy.** `"Hello, $name"` -> `"Hello, ${name}!"` is a plain string update; both sides interpolate.
