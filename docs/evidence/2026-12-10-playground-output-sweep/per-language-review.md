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
