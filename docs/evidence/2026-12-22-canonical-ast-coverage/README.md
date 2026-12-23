# Canonical AST coverage audit (2026-12-22)

How much of what the parsers produce can `intentumdiff-ast` v0.1.0 already name? This is the
first step of the experiment to drive facts from the canonical AST. It measures; it changes no code.

## Result

| Measure | Value |
| --- | --- |
| Corpus | `tests/fixtures/language_assessment`: 767 cases, both sides, 75 languages |
| Sources parsed | 1,523 (11 deliberately incomplete probes fail to parse) |
| Semantic-tree nodes | 23,838 |
| Nodes with a canonical category | 9,243 (38.8%) |
| Languages with no categorised node | 13 |
| Languages under 25% / 25-50% / 50% and over | 32 / 15 / 28 |

The language argument makes no difference yet: `categorize(type, language)` and
`categorize(type, "")` disagree on 32 nodes of 23,838.

Languages with nothing categorised: clojure, css, dax, generic, gitignore, graphql, m, make,
ocaml, po, qsharp, reasonml, sas.

Selected languages: tsql 9%, sql 24%, bash 28%, php 35%, csharp 38%, c 41%, cpp 43%, go 49%,
kotlin 50%, mfl 54%, javascript 55%, java 57%, python 59%, rust 59%, yaml 61%, typescript 64%,
ruby 68%, swift 74%, json 99.5%, ini 100%.

## What is missing

Uncategorised nodes grouped by what their type name says they are. A group with no category in
the vocabulary needs a new one; the others need more type names mapped.

Correction (same day): the block / body group is not a gap. `intentumdiff-ast` treats those
types as wrappers and collapses them during normalisation (`is_wrapper_type`), so they are
uncategorised on purpose. The headline percentages count them as uncategorised all the same.

| Group | Nodes | Languages | Category today | Examples |
| --- | --- | --- | --- | --- |
| literal | 1,624 | 28 | `Literal` | `string_field`, `literal`, `string_lit`, `template_literal` |
| block / body | 999 | 37 | none, by design | `block`, `compound_statement`, `statement_list` |
| argument | 727 | 22 | none | `argument`, `argument_list`, `arguments` |
| operator expression | 698 | 27 | none | `binary_expression`, `operator`, `unary_expression` |
| declaration / assignment | 622 | 26 | `Assignment` | `variable_declaration`, `lexical_declaration` |
| identifier / name | 543 | 15 | `Identifier` | `variable`, `name`, `word`, `scoped_identifier` |
| parameter | 450 | 23 | none | `parameter`, `parameters`, `formal_parameters` |
| function | 411 | 19 | `FunctionDeclaration` | `function_declarator`, `func`, `function_statement` |
| type | 396 | 17 | `TypeReference` | `type_expression`, `predefined_type`, `type` |
| import | 178 | 11 | `Import` | `preproc_include`, `require_spec`, `use_list` |

These ten groups are 6,648 of the 14,595 uncategorised nodes. Four of them (block, argument,
operator expression, parameter) have no category at all and account for 2,874 nodes.

Tier-1 control flow that is still unnamed: functions in 19 languages (`func` in wat and wast,
`function_statement` in powershell and vbnet, `method` in ruby, `procedure_declaration` in odin);
`foreach_statement` (csharp), `enhanced_for_statement` (java), `for_clause` (go);
`throw_statement` (java, javascript); `case_statement` (bash).

## What this means for facts

The playground sweep of the same day reports 326 changes, 276 with no facts. Categorising the
changed node of each:

| | Changes |
| --- | --- |
| Changed node has a canonical category | 124 of 326 |
| No facts, but the changed node has a category | 83 of 276 |
| No facts and no category | 193 of 276 |

So a "what kind of thing changed" fact taken from the canonical category would reach 83 of the
276 fact-less changes today. Reaching the other 193 needs the vocabulary above first.

## Limits

- The fixtures are small probes. Conditionals (54 nodes) and loops (34) are rare in them, so
  the control-flow gaps above are a lower bound.
- The grouping matches on type names. It is a guide to the work, not a classification.
- Counts are of pruned semantic-tree nodes, which is what the engine normalises for every
  language except Python.

## Reproduce

1. Build intentumdiff-python against this core (`scripts/provision_build_inputs.py`).
2. `python node_type_histogram.py tests/fixtures/language_assessment hist.json`
3. Build `categorise.rs` as a binary depending on `intentumdiff-ast` v0.1.0 and `serde_json`,
   then `categorise < hist.json > categories.json`.

`coverage.json` holds the per-language totals and every uncategorised type with its count.
