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

## The order of attributes

In JSX, Vue, Svelte, Astro and MDX, an element whose attributes changed places is equivalent only
when no two that traded places can affect each other. If they can, the review has one change:
"Reorder attributes 'id', '{...p}' -> '{...p}', 'id'; their order can change the result". Rules:
`crates/rust-core-host/src/attribute_order.rs`. (The HTML parser sorts attributes itself.)

These keep their order:

- A spread, `v-bind="obj"`, `v-on="obj"` or a name known only at run time (`:[key]`), against
  every other attribute.
- Two attributes of one name, however it is written: `id` and `:id`, `class` and `className`,
  `@click.stop` and `@click`.
- Directives with code of their own, against each other: `bind:`, `use:`, `transition:`,
  `v-model`, custom Vue directives. In Svelte, and for `v-model`, also against event listeners.
- `value` and `checked` against `type`, `min`, `max`, `step` and `multiple`, unless all are plain text.
- A value that can have an effect (a call, `new`, `await`, an assignment), against every value
  that is not a constant. Reading a variable or a property is taken to have no effect.

## The amount of space

One space and two are the same between the words of a CSS or SCSS value, a doctype, a Markdown or
MDX paragraph, heading, list item or quote, and a statement in the script of a web component. A
space and no space are not. Rules: `crates/rust-core-host/src/layout_spelling.rs`.

A change of the spaces is reported in a string, a template literal, a regular expression, a custom
property (`--x`), an attribute value, `<pre>` and `<textarea>`, a code span or block, the address or
title of a link, and for two spaces at the end of a line, which are a line break. So is a new
alignment of a table column. Where the parser joins such spaces, a review that would have no
change looks at the source again (`significant_space.rs`).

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
