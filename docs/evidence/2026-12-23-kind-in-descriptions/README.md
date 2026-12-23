# The construct kind in descriptions

**Date:** 2026-12-23

A description named the changed thing by its grammar node type: `Insert ->
preproc_include('<stdbool.h>')`. The routed review now writes the canonical kind where it is the
plainer word for the same thing: `Insert -> import('<stdbool.h>')`.

## Result on the playground examples

Every language's playground example was run through the playground server before and after
(`sweep.py`; 326 changes, no errors).

| | Before | After |
|---|---|---|
| Descriptions that show a grammar node type | 161 | 106 |
| Descriptions reworded | - | 67, across 35 languages |

Every reworded description is listed in `changes.txt` (the "before" text was captured cut to 100
characters). Nothing else in the output moved: the same 326 changes, the same facts.

## What is deliberately not reworded

A description is what a reviewer reads, so the kind replaces the grammar's word only where it
loses nothing.

- **Vaguer kinds are not used.** `string_literal` stays (a `literal` drops "string"),
  `variable_declaration` stays (it is not an `assignment`), and `select_item`, `rule_set` and
  `pair` stay (a `clause`, `mapping` or `key_value` says less).
- **A kind that would mislead is not used.** A TypeScript `interface_declaration` is a class to
  the vocabulary and not to a reader; an SCSS `include_statement` (a mixin call) is grouped with
  imports and is not one. The first sweep showed both; they now keep the grammar's word.
- **Words that are already plain stay.** `command`, `method`, `procedure`, `operation`.
- **Labels are never touched.** A label quotes the user's source, which may itself contain text
  shaped like `call_expression('x')`.

## What remains

106 descriptions still show a grammar node type. The largest groups are types the vocabulary has
no readable word for (`sas_statement`, `ps_statement`, `property_value`, `expression_statement`)
and the ones kept on purpose above.

The `construct_kind` fact still reports `import` for an SCSS `@include` and `class` for an
interface. The fact is allowed to be lossy; whether those two are lossy or wrong is a question for
`intentumdiff-ast`.

## Checks

- `cargo test --locked --release` with every component staged: 845 passed, 0 failed.
- The Python package built against this tree: 3,996 passed, 0 failed, 224 skipped.
