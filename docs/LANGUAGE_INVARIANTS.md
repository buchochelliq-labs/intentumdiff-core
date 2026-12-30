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

## The spelling of Markdown

These say the same, and are equivalent: `*`, `-` and `+` before a list item, the numbers after the
first item, the outer pipes and the padding of a table, the length of a rule or an underline, the
`#`s that close a heading, and HTML comments beside other HTML. All other text counts, also where
the parser gives it no label: a table cell, the order of rows, `[ ]` and `[x]`, the address of a
reference link, and an HTML block. Rules: `prose` in `crates/rust-core-host/src/unparsed_text.rs`.

## Things that changed places

When a review would have no change, and two neighbours traded places or one went to another parent,
that is the change: "Reorder element('b') from sibling 2 to 1", "Move assignment('x') to
block('D')". This covers documents, data, declarations and SQL, not the statements of a program
(`sibling_order.rs`). The attributes of an HCL block and the assignments of a Metaforge block are
looked up by name, so their order is equivalent unless a name is there twice.

In Vue, Svelte and Astro, an element that ends elsewhere holds other content, and that is reported
too: "Move the end of 'div'" (`tag_nesting.rs`).

## Files that a parser cannot read

A parser may answer a file that is not in its language with an empty tree, such as an nginx
`.conf` file in the INI parser. Such a file is compared by its text, without layout and comments.

Nothing in the name of a `.sql` file says which database it is for. When the SQL parser cannot read
it, the T-SQL and PL/SQL parsers are asked, with the whole text of both versions. One that knows
both versions as its own, and reads them, does the review. This is done for a live review and a Git
review, and not when the caller names a language or a parser.

## Text that is in no node

Equal trees do not prove that two files mean the same. Some text is in no node, such as a closing
tag, and in a label a run of spaces counts as one space, also inside a string. So before a review
says "equivalent", `unread_marks.rs` reads some marks from both sources, without a parser. When one
differs, the review reports it. The check never turns a change into "equivalent".

| Language | What both files have to share |
|---|---|
| XML | end tags, whole tags, no attribute twice, namespaces, one declaration, no loose `<` or `>` |
| HTML | end tags, except those that HTML makes optional (`</li>`, `</body>`); whole tags; the strings and brackets of a script |
| CSS, SCSS | the `;` between two declarations, the block that each declaration is in, strings |
| Makefile, Dockerfile | strings, how each line begins (a `\` continues a line); in a Dockerfile also every `=` outside `ENV` and `LABEL` |
| INI | how each line begins, and an indent that makes a line go on with the value above it |
| HCL | no line break inside an attribute, and one between two; the words `in` and `if` |
| AsciiDoc, LaTeX | an indent that makes a block of code; the lines of `verbatim` and the like |
| PO | the quotes around each text |
| PL/SQL, T-SQL | strings, with `q'[...]'`, and every comma |
| MDX, Vue, Svelte, Astro | the quotes of an import, and what is inside which element |

A `;` before a `}`, an order of attributes that cannot matter, and the indent of a `}` stay
equivalent.

When a review of documents or data has no change left and no proof of equivalence either, it says
which words differ. YAML and XML are left out: they write one thing in several ways.

## Two spellings of one thing

A parser leaves `array(` and `[` out of the hash on purpose, because `array(1)` is `[1]`. The check
for text that is in no node cannot tell this from a word that a parser forgot, so the spellings with
a twin are listed in `same_spelling.rs`. Each rule names the node where both forms always mean the
same.

- PHP: `array()` and `[]`, `list()` and `[]`, `<>` and `!=`, `case 1;` and `case 1:`, keywords in
  any letter case
- Ruby: `f(1)` and `f 1`, and `then` before a new line. Not `f()` and `f`, nor `super()` and `super`.
- Perl: `foreach` and `for`
- Lua: `f("a")` and `f"a"`, `f({1})` and `f{1}`
- R: `'a'` and `"a"`, `\(x)` and `function(x)`
- HCL: a comma or a new line between the elements of an object, `:` and `=` after a key
- GraphQL: the first `&` after `implements`, and the first `|` of a union
- CSS and SCSS: `a>b` and `a > b`
- Kotlin and Groovy: `"${a}"` and `"$a"`, when no letter follows. In Groovy `"${a}.b"` is not `"$a.b"`.

**XML names** (`xml_names.rs`). `<a:item xmlns:a="http://x">`, `<item xmlns="http://x">` and
`<c:item xmlns:c="http://x">` are one element. The rename of a prefix is still reported when it may
mean more:

- the prefix is in a value or a text, as in `xsi:type="a:T"` or `select="a:b"`, or in the value of
  an attribute whose name contains `prefix`. The namespace that it stands for counts as well.
- a value without a prefix may be a name in the default namespace: `type="T"`, `ref`, `base`
- the namespace is in no name of the file
- the file has a `<!DOCTYPE>` or an XML signature

**Reported although it changes nothing**, because the proof is missing: a regular expression with
other delimiters, `` `a` `` and `$(a)` in Bash, and `<-` and `=` in R.

## SQL statements that moved

A statement is looked for on the other side of a script, first unchanged and then edited. Two forms
are one statement only when both do the same to the same table, share most of their words, and each
is the only best match of the other. Then the review reports one move and the parts that changed.
Any other statement was added or removed.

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

## dbt models

A `.sql` file with Jinja in it is reviewed as `dbt-sql` (#384). The SQL component has a reader for it
that takes Jinja and SQL together. It does not check the SQL, so half a clause in a branch, or both
branches of an `{% if %}`, are read like any other text. The review is of the source: what a macro
expands to is not known.

**Which files.** The whole text of both versions decides, not the project around it:

- Jinja in the code of one of them: `dbt-sql`. No SQL has a `{{`, `{%` or `{#` there.
- `{{ ref(...) }}` or `{{ source(...) }}` in a comment: `dbt-sql`. dbt runs it, and `-- depends_on:`
  relies on that.
- Jinja only in strings or other comments: SQL. `dbt-sql` is asked when no SQL parser can read the file.
- No Jinja: as before.

**What is equivalent.** Only two files with the same tokens in the same order. These do not count:

- layout, SQL comments and `{# #}` comments
- the letter case of keywords and standard functions, `<>` for `!=`, and `INNER`, `ASC`, the `OUTER`
  of a `LEFT JOIN` and the `AS` before a name
- in a tag: spaces, the kind of quotes, and the comma after the last argument

**What is reported although it often changes nothing:**

- `{%-` for `{%`, and every other change of whitespace control
- a space beside a tag where two words would touch without it, as in `a{% if b %}_c{% endif %}`.
  The first and last word of a macro count, because its caller may write a word beside them.
- words after a tag in a comment: what the tag writes may end the comment

A tag or a block that does not close cannot be read, and the review says so.
