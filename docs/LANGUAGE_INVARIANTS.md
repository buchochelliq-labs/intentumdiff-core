# Language invariants

Invariance rules let the engine hide, group, or downgrade changes that do not affect the
meaning a reviewer cares about — **only when it can explain why**, and always preserving the
raw evidence in metadata/`change_groups`.

## Taxonomy

`syntactic_trivia` · `grammar_equivalence` · `canonical_value_equivalence` ·
`unordered_collection_equivalence` · `contextual_equivalence` · `refactoring_equivalence`

## Rule shape (the data-driven catalog)

Rules live in the shipped `rules.yaml` catalog (validated against its schema) with: a stable
`id` (e.g. `python.string.escape_equivalence`), `languages`, the pipeline `stage`, a
`guarantee` level (spec/parser/project/heuristic), firing `guards`, an optional
`canonical_value`, preserved `evidence`, and a `risk` grade:

- **green** — safe from syntax/value semantics alone (hidden by default)
- **amber** — safe only with explicit guards or project context
- **red** — never hidden by default; grouped or annotated instead

Evaluation happens in the engine (`invariance_groups`); the allowlisted evaluator set rejects
arbitrary code in rule definitions.

## Comments that are not trivia

Comments are syntactic trivia, so an edit to one is style-only. Some comments are instructions to a
tool, and an edit to one of these is reported (#397). There are two node types:

- `directive`: can change what is built, how the file is read, or what it returns
- `check_directive`: only changes what a type checker reports

| Language | `directive` | `check_directive` |
| --- | --- | --- |
| Any with `#!` on line 1 (not Rust) | The shebang line | |
| Go | `//go:NAME` at the start of a line, `// +build` | |
| Dockerfile | `# syntax=`, `# escape=` and `# check=` at the top of the file | |
| SQL, PL/SQL | `/*! ... */`, `/*+ ... */`, `--+ ...` | |
| JavaScript, TypeScript | `/// <reference ... />`, and `@jsx`, `@jsxFrag`, `@jsxRuntime`, `@jsxImportSource` in a block comment | `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `@ts-check` |
| Python | `coding:` on line 1 or 2 | `# type: ignore` |
| PowerShell | `#Requires` | |

Rules:

- A form counts only where its tool reads it. `// use @ts-ignore here` is an ordinary comment.
- Spacing is ignored, except inside quotes. So is a reason written after a `check_directive`.
- Text in a string is never a directive. Nor is a line inside a longer block comment, except a
  `@jsx` pragma.
- A `check_directive` whose line of code was also edited, added or deleted is not reported
  separately. The edit to that line is.
- Directives in other languages, and linter comments such as `# noqa`, are still style-only.

## SQL that is not read

The SQL parser covers standard SQL and the common Databricks, Spark and Snowflake forms (#398). A
change to one of these is always reported, but only as changed text, such as "Change '1' to '2' in
program", or as a comparison of the whole file:

- `QUALIFY` in a query with no `FROM`, and `qualify` as an unquoted table alias
- Snowflake's `SAMPLE` as a short form of `TABLESAMPLE`
- `CLUSTER BY`, `DISTRIBUTE BY` and `SORT BY` in a query
- A pipe that starts with `VALUES`, or that uses `LATERAL VIEW`
- `CREATE TABLE ... CLUSTER BY` with neither columns nor a query
