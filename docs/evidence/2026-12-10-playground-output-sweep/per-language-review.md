# Per-language review of the playground examples (0.0.3b4)

Each language's built-in example, read by hand against what a reviewer would expect.
Ratings: **good** (a reviewer would accept it as is), **fair** (correct but raw or noisy), **poor** (misleading, duplicated or missing).

| Language | Rating | Findings |
| --- | --- | --- |
| abap | fair | Correct coverage. The descriptions use raw node names (`signature`, `write_statement`, `data_declaration`). |
| adf | good | Domain-aware: `activity('LogSuccess (WebActivity)')`, `parameter('targetFolder : string')`. Good target quality. |
| asciidoc | good | "Change section level 1 title 'Old' -> 'New'". Good target quality. |
| asm | good | Every instruction and label change reported accurately. |
| assemblyscript | good | "Change AssemblyScript binary expression in square: * -> **". |
| astro | fair | Wrapping `<h1>`/`<p>` in new `<header>`/`<main>` is reported only as two insertions. |
| bash | fair | `echo` moving into the new `greet` function is a delete plus an insert, with no "moved into function". |
| c | poor | No "Change signature" for `greet` gaining `excited`. The call-site argument is `Insert -> true('true')`, with no context. |
| clojure | poor | New `multiply` defn is `Insert -> list_lit('multiply')`. Multi-arity conversion is two `list_lit` inserts. Renames are correct. |
| cmake | good | `Insert -> argument('utils.c')`. |
| cpp | poor | `parameter_declaration('parameter_declaration')` and `expression_statement('expression_statement')` fallback labels. `std::string` -> `const std::string&` is split into `type_qualifier` and `reference_declarator` inserts. `endl` -> `"!\n"` is a cross-type update. There's no "Change signature". |
| csharp | fair | Concatenation -> `$"..."` is `Update binary_expression('name') -> interpolated_string_expression(...)`. It should be named "Use string interpolation". |
| css | fair | Inconsistent: `background` -> `background-color` is a delete plus an insert in one rule and an Update in the next. Value updates are good. |
| dart | poor | Each parameter rename is reported three ways: delete+insert `formal_parameter`, Rename, and Update identifier. Block body -> arrow body is `Update block('block') -> additive_expression('x')`. Concatenation -> interpolation is unnamed. |
| databricks / databricks-workflow | good | Domain-aware (`task('transform (notebook_task)')`). The two language ids serve the identical example. |
| dax | good | Measure insert, and a query update with its full text. |
| delphi | fair | Readable whole-statement updates. Concatenation -> `Format(...)` is unnamed. |
| dockerfile | fair | Good coverage of the multi-stage rewrite. Labels drop key detail: `copy_instruction('COPY /app/node_modules')` loses `--from=builder` and the destination, and `expose_instruction('EXPOSE')` has no port. |
| elixir | poor | `binary_operator('binary_operator')` fallback label. Concatenation -> interpolation is reported three times. Renames are plain identifier updates. `do` block -> `do:` is a delete plus an insert. New `multiply` is `Insert -> call('multiply')`. |
| generic | good | Line-level fallback, as intended for unknown languages. |
| gitignore | good | "Adds an ignore rule for .env". Good target quality. |
| go | fair | Renames are correct. Spurious `Move type_identifier('int') -> type_identifier('int')`. Inlining `result` is deletes plus inserts. |
| gomod | good | Version update. |
| graphql | good | Field insert. |
| groovy | poor | Typing `greet`'s parameter is `Insert -> formal_parameters('(String name)')`. Renames are identifier updates. No "Change signature" for `greet`. |
| haskell | poor | Each rename is reported twice (pattern and use) as variable updates. `++ "!"` is `Insert -> infix('name')`. |
| hcl | fair | `template_literal` raw term. The instance_type change is reported twice: value update plus `attribute("instance_type") -> attribute("instance_type")`. |
| html | fair | Wrapping existing elements in `<header>`/`<main>` is only two insertions. |
| ini | good | Value update and setting insert. |
| java | poor | Each of 4 renames is reported three ways (delete `formal_parameter`, insert `formal_parameter`, Rename): 12 changes for 4 renames. |
| javascript | poor | Function -> arrow conversion is `Update function_declaration('greet') -> lexical_declaration('lexical_declaration')`, and the template-literal and `**` changes inside are hidden. `var` -> `const` is a delete plus an insert instead of one update. |
| json | good | Value updates and pair inserts. |
| kotlin | fair | Whole-statement text updates. Renames are inside a `signature` text update, not Rename. Block -> expression body is `return_statement -> expression_statement`. |
| latex | good | "Change section title". |
| lua | poor | Concatenation -> `string.format` is 4 raw changes, including `function_call('')` with an empty label. Renames are duplicated by `binary_expression` delete+insert. "Signature change" for adding `local` is acceptable. |
| m | good | Step update, step insert, output update. |
| make | good | Recipe update, rule insert. |
| markdown | good | Paragraph update, section insert. |
| mdx | fair | Edited paragraphs are delete plus insert rather than updates. Otherwise accurate. |
| ocaml | fair | `Update value_body('41') -> value_body('42')`: should name the binding (`answer`). |
| odin | fair | One-line reformat of `add` correctly treated as style. Spurious `Insert -> call_expression('add(3, 4)')`: that call already existed and only gained a `"add:"` argument. |
| perl | fair | Whole-statement updates are readable. Renames are hidden inside an assignment text update, not reported as Rename. |
| php | poor | 12 changes. Every added type is a separate `Insert -> primitive_type('int')`. `binary_expression('binary_expression')` fallback label. Concatenation -> `{$name}` is three changes. It should read "Add type declarations" plus "Use string interpolation". |
| plsql | good | Declaration, call update, assignment and function inserts. |
| po | good | msgstr update. |
| postscript | fair | Font size `12` -> `14` is a delete plus an insert, not an update. |
| powershell | fair | Inline params -> `param()` block is delete plus insert, with no name for the conversion. |
| proto | good | `int32` -> `int64` and field insert. |
| puppet | poor | The new class parameters are reported twice: `parameter_list` insert plus each `parameter` insert. `'Hello, World!'` -> `$message` is reported twice: string->variable update plus `attribute("message") -> attribute("message")`. |
| python | poor | `binary_operator('name')`, `parameters('parameters')` and `assignment('assignment')` labels. Concatenation -> f-string is unnamed. Adding annotations is "Change signature", not "Add type annotations". `has_computation` flips on `greet`. Renames are correct. |
| qsharp | good | Readable signature and statement updates. |
| r | fair | Wrapping in `paste0(...)` is `Insert -> arguments(...)`. New `multiply` function is `Insert -> binary_operator('multiply')`: wrong kind. Renames are correct. |
| reasonml | fair | Same as ocaml: `value_body` should name the binding. |
| ruby | fair | Concatenation -> interpolation is three changes (`binary('name')` update, string update, interpolation insert). Renames are correct. |
| rust | poor | `n * n` -> `n.pow(2)` is `Update binary_expression('n') -> call_expression('call_expression')` plus two noise inserts (`field_expression`, `arguments`). |
| sas | fair | Edited statements (`cats(...)`, `put`) are delete plus insert rather than updates. |
| scala | poor | Each rename is reported three ways. Concatenation -> `s"..."` is `Update infix_expression('name') -> interpolated_string_expression(...)`. |
| scss | good | Value updates, mixin/include inserts. `blue` -> `#2563eb` doesn't name `$primary`. |
| sql | fair | Detailed and correct, but `Update from(...)` (whole clause text) duplicates the `relation` and `binary_expression` updates under it. |
| squirrel | poor | `binary_expression('binary_expression')` fallback label. Each rename is reported three ways. |
| svelte | good | All inserts reported. `assignment_statement('count')` repeats the content of the inserted function. |
| swift | fair | Readable whole-statement updates. Concatenation -> `\(name)` is unnamed. |
| toml | fair | `Update integer('8080') -> integer('9090')` doesn't name the key (`port`). |
| tsql | poor | Wrong mapping: `Update select_item('id') -> select_item('u.id u.name u.email COUNT(o.id) AS order_count')` maps one item onto all four. It duplicates the `select_clause` update. |
| tsx / typescript | fair | Identical correct output for both. `{ id: id }` -> `{ id }` is delete `pair` plus insert `shorthand_property_identifier`, although it's equivalent shorthand. |
| vbnet | fair | Readable statement update. Concatenation -> `$"..."` is unnamed. |
| vue | good | All inserts reported. Wrapping `<h1>` in `<div>` is an insert only. |
| wast / wat | fair | Naming the parameters (`$a`, `$b`) is 6 raw changes (`signature`, `instruction('0')` -> `identifier('$a')`). It could be one "Name parameters" change. |
| xml | fair | `Update text('1.0') -> text('2.0')` doesn't name the element (`version`). |
| yaml | fair | `Update double_quote_scalar('1.0') -> double_quote_scalar('2.0')` doesn't name the key (`version`), and uses a raw term. |
| zig | good | Function insert, string update, statement insert. |

## Patterns (what to fix in core, by reach)

1. **Unnamed common rewrites.**
   - Concatenation -> interpolation in 15 languages: csharp, dart, delphi, elixir, groovy, kotlin, lua, php, python, r, ruby, scala, squirrel, swift, vbnet.
   - Block -> expression body: dart, elixir, javascript (arrow), kotlin.
   - Adding type annotations: groovy, php, python, typescript.
   - Object shorthand: typescript.

   Each is either a cross-type Update with a fallback label, or 2 to 4 raw changes.
2. **One edit reported several times.**
   - Renames are reported three ways in java, scala, squirrel and dart, twice in haskell, and as plain updates in elixir and groovy.
   - Whole-clause updates repeat their sub-updates in sql, tsql, hcl and puppet.
   - Elixir reports concatenation -> interpolation three times.
3. **Value updates don't name what changed.** yaml, xml, toml, ocaml, reasonml and scss give the value without its key, element or binding. A reviewer wants "version: 1.0 -> 2.0".
4. **Fallback labels and raw grammar terms.** For example `binary_operator('name')`, `parameters('parameters')`, `expression_statement('expression_statement')`, `call_expression('call_expression')` and `lexical_declaration('lexical_declaration')`, seen in cpp, elixir, javascript, php, python, rust and squirrel.
5. **Wrong kind or wrong mapping.**
   - r `multiply` is a `binary_operator`, clojure `defn` is a `list_lit` and elixir `def` is a `call`.
   - tsql maps one select item onto four.
   - odin reports an existing call as inserted, and go reports a spurious `Move int -> int`.
6. **Wrapping is invisible.** html, astro and vue report the new wrapper element but not that existing content moved inside it.

The domain-aware languages are good targets for the rest: adf, asciidoc, databricks, gitignore, latex.

## Ratings

74 language ids. Three rows cover two ids each: databricks, tsx / typescript, wast / wat.

**good 26, fair 31, poor 17** (total 74).
