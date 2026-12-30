# Changelog

## Unreleased — v0.0.3 correctness foundation

- **dbt models and macros can be reviewed.** A `.sql` file with Jinja in it is read together with its tags, so an edit of a
  `ref()`, a `config()` argument, a condition or a macro's parameter is reported, and formatting is not.
- **Fewer real changes are missed in documents, configuration and markup.** A broken end tag, a missing `;` between two
  declarations, a second space inside a string, and edits to Markdown tables, task boxes, reference links and HTML blocks were
  called equivalent. So were edits to `.conf` files that the INI parser cannot read. Content that leaves an element in Vue,
  Svelte or Astro is reported, and so are neighbours that trade places.
- **Fewer wrong claims in data, configuration and SQL.** A line break or an indent that has a meaning is not called layout, and
  swapped keys are equivalent in more files. A SQL statement that moved and was edited is one move and its edit. A `.sql` file
  for SQL Server or Oracle is read by the T-SQL or PL/SQL parser when the SQL parser cannot read it.
- **Programs: fewer lost and false changes.** An edit of a word such as `final` inside an `if` is not lost, and removing a function
  says nothing about the next one. Python 3.13 type parameter defaults, large files and very long expressions can be reviewed.
- **26 parsers are updated (registry #43 to #45).** PowerShell reads scripts with nested blocks, and its changes name the class,
  method, member or parameter. OCaml is read with a real grammar. Java keeps primitive and array types. A comment between
  parameters (JavaScript, TypeScript) or selectors (CSS, SCSS) and white space at the end of a line of a Dockerfile are no
  change. Ten languages, among them JavaScript, TypeScript, Go, C# and C++, read deeper code.
- Windows ARM64 admits the registry #44 PowerShell component (`95752a8d…`, PowerShell parser PR #11), which that parser's CI
  compiled on real Windows ARM64 with fuel-metered Wasmtime 48.0.7 (run #52585514155). The earlier three stay admitted.
- **Changes are described in plain words, with their place.** `Update integer_scalar('3') -> integer_scalar('5') in
  block_mapping_pair('retries')` is now `Change server.retries from 3 to 5`, and an edit in code names its function and class:
  `Change operator '>' to '>=' in function 'Cart.total'`. Long texts are cut to the part that differs. Only the `description`
  field changes, which is for people and [not for parsing](docs/CLI_JSON_SCHEMA.md); what is reported is the same.
- **A real change is no longer called equivalent when only a word or mark without a name differs**, such as
  `yield from a` to `yield a`, `a[1:2]` to `a[1::2]` or `except*` to `except`. It is reported with the code around it, in
  every language and on every route.
- **The order of attributes is judged** in JSX, Vue, Svelte, Astro and MDX: a new order is equivalent when it cannot matter,
  and is reported when it can, for example around `{...props}`.
- **An extra space between two words is no longer a change** in CSS, SCSS, HTML, Markdown, MDX and web component scripts, nor in
  ABAP, Delphi, Java, Kotlin, PL/SQL, Protocol Buffers and VB.NET. Spaces that count are now reported in code spans, `<pre>`,
  regular expressions and Markdown line breaks, and so is the alignment of a table.
- **SQL with an array or an index no longer reports comments and keyword case as changes.** `select a[0] from t` and
  `SELECT a[0] FROM t` are equivalent.
- **Coding agents can ask IntentumDiff about a change (#86).** `intentumdiff mcp` is a Model Context Protocol server with four
  tools that only read: `review_changes`, `review_edit`, `find_broken_uses` and `find_uses`. It speaks protocol 2026-07-28 and the
  earlier ones that open with `initialize`. `mcp_answer` serves the same to a binding. See [MCP.md](docs/MCP.md).
- **The impact graph follows JavaScript and TypeScript (#378)**, JSX included, in `intentumdiff impact`, `impact_review`,
  `impact_graph` and the live operation. Imports, re-exports, default exports, CommonJS, `tsconfig` paths and the repository's own
  packages are followed. On five projects it linked every use of a function that TypeScript finds, and most uses of methods. See [the evidence](docs/evidence/2026-12-28-impact-typescript/README.md). The engine now has the TypeScript grammar
  built in, `tree-sitter-typescript` 0.23.2.
- **A whole project can be reviewed without git (#345).** `intentumdiff tree old new` compares two folders,
  and `intentumdiff pairs` reviews a list of file pairs from any version control system. Both give the output of
  `intentumdiff git --json`, moves between files included. See [CLI_JSON_SCHEMA.md](docs/CLI_JSON_SCHEMA.md).
  `render_cli_commit_review` gives a binding the same output, so that its commands print what these do.
- **A MetaForge block moved to another file is reported as a move (#345)**, in git reviews too: "'users' moved
  from 'a.mfl' to 'b.mfl'", with the kind of block (`table`, `entity`). It is matched by kind and name, so a
  deleted table is not matched with a new entity of the same name.
- **New accuracy scorecard (#380).** The 5,054 benchmark cases were run again: all 666 real changes are found, where 49 were
  missed in November. See [the scorecard](docs/evidence/2026-12-28-external-scorecard/README.md). CI fails if a
  real change is called `equivalent`.
- **Each review says how well its language has been measured (#385)**, in `metadata.language_support`: `measured`, `limited`,
  `unmeasured`, or `text_comparison` when the parser was not used. The levels are generated from the scorecard.
  See [LANGUAGE_SUPPORT.md](docs/LANGUAGE_SUPPORT.md).
- **A Markdown section that was given another title and edited too shows both changes (#55).** It was one section deleted
  and one added, which hid the edit. At least half of its words must be the same.
- **Commit JSON for Python files names its engine (#228)**: `metadata.engine_owner` was missing, so the Python binding
  refused the whole commit.
- **A signature change says what kind of parameter was added (#332).** `fact_delta` now has `default_count`,
  `keyword_only_count`, `has_variadic` and `has_kwargs` beside `param_count`, so a new required parameter differs
  from a new optional one. Python's bare `*` and `/` are not counted as parameters.
- **Statements that changed places are reported** in T-SQL and CMake: "Reorder statement select_statement('SELECT b FROM u')
  from sibling 1 to 0". The review was "incomplete" and listed nothing.
- **A SQL statement that was added, deleted or moved is one change.** A new statement at the top of a script read as deletions
  inside every statement below it.
- **Cells of a Databricks notebook are reviewed.** In a Python, SQL, Scala or R notebook saved as source, the lines of a
  `%sql`, `%run`, `%pip` or Markdown cell are `MAGIC` comments, and an edit to them was called style only.
- **Another spelling of the same value is `equivalent` (#50)**: `1.0` and `1e0` in Python, JavaScript and TypeScript, `0xff` and
  `255` in C, C++, C#, Go, Java and Rust too, and `"\u0061"` and `"a"` in JavaScript, TypeScript and JSON. Values are compared
  exactly: `9007199254740992` and `9007199254740993`, `1` and `1.0` in Python, and `-0` and `0` are still changes.
- **A file that a formatter changed is `equivalent` (#50)**: other quotes or another spelling of a number, together with other
  spacing, as Black writes Python. Python files with such an edit were "incomplete", as were all Python files in which only quotes changed.
- **Removing a `# type: ignore` or `@ts-ignore` is reported when its line only got other quotes or spaces.** It was hidden, because the
  edit of the line was expected to be reported.
- DAX: spaces and comments inside an expression are layout, so `SUM(T[a])` to `SUM( T[a] )` is no change.
- The Rust tests run the edit matrix for all 75 languages instead of 4 (#23), and TSX, WAST and Databricks have a test file of
  their own (#28).
- **New DAX parser (registry #42).** A formula written as Power BI shows it, `Total Sales = SUM(Sales[Amount])`, is read as a measure.
- **An added or deleted function, class or other named item carries its source text (#330)** in `text_diff`, on one line and
  at most 120 characters long, as edits already do. Items of more than 4 KB have none.
- "Reorder decorator decorator('@b') from sibling 1 to 1" now says "Reorder decorator('@b') relative to its siblings" (#48).
- **Edits of text that a parser gave no node were called "equivalent".** They are reported now: `entity "A"` to `dimension "A"` in MetaForge, `$a + $b` to `$x + $b` in Perl,
  a parameter's type in Odin, PowerShell and AssemblyScript, a Kotlin property's value (`val a = 1` to `val a = 2`),
  any edit of a DAX measure written as `Name = expression`, `EXPOSE 3000` to `EXPOSE 7000` and `COPY --from=` in a Dockerfile, and anything past character 120 of a string in Ruby, Groovy and CMake.
- A GraphQL field, argument or type that is added or removed is one change. Its `:` was also reported, as
  "Add ':' to graphql_document('graphql')".
- **"Parser payload changed in block("A"); source evidence retained"** now says what changed:
  "Change 'entity' to 'dimension' in block('A')".
- **HTML text beside a nested tag was lost (html-parser#4).** Changing `Hello` in `<p>Hello <b>world</b></p>`,
  the text of an `<option>` with no end tag, or text outside every tag was called style-only. Each piece
  of text is now reported by itself, at its own position. Line breaks, indentation and comments
  beside a tag are not changes.
  An unclosed `<script>` or `<style>` no longer hides the edits in it. Tag case (`<p>` to `<P>`) and the
  order of attributes are not changes (registry #40).
- **JSX text that is only indented again is no longer a change (js-ts-parser#6, registry #40).** Text over
  several lines is compared as it is rendered.
- **New T-SQL, JSON, JavaScript/TypeScript and CMake parsers (registry #41).** Re-wrapping a T-SQL script is not a
  change, and a stored procedure is read as statements. JSON commas and escapes that no dialect allows, and
  CMake files that CMake refuses to read, are parse errors. The case of a CMake command name is not a change.
- **A `go.mod` change names its module (gomod-parser#4).** "Update version('v1.2.0') ->
  version('v1.3.0')" now ends with "in require_spec('d.e/f')". So does an added or removed `// indirect`.
- **Comments that instruct a tool are no longer style-only (#397).** A changed Go build tag, shebang,
  Dockerfile `# syntax=`, database hint, `@jsx`, `#Requires`, Python `coding:` or TypeScript
  `/// <reference>` is now a change with node type `directive`. `@ts-ignore` and `# type: ignore`
  give `check_directive`, because they only affect the type checker. Other comments are style-only
  as before. The full list is in [LANGUAGE_INVARIANTS.md](docs/LANGUAGE_INVARIANTS.md).
- **Python text beside an escape was lost (#401).** With an escape such as `\n` in a string, a change to
  the rest of its text was called style-only in VS Code, the live server and whole-commit reviews: `'a\nb'`
  to `'a\nc'`, or a docstring. It is now an update of the string. Comparing two strings or files with the Python API was not affected.
- A comment between the statements of a loop or condition, or inside a long call or `?:`, is no longer
  reported as an update of the statement in Go, C, C++, JavaScript, TypeScript and the other languages
  whose comments the engine knows (#401).
- **More real changes are reported in TypeScript, JavaScript, C, C++ and YAML (#401, registry #38 and #39).**
  Removing `readonly` or `static`, `key?` to `key`, `let` to `const`, `unsigned` to `signed`, `a.b` to
  `a->b`, `delete[]` to `delete`, and any edit inside a YAML `run: | # comment` block were called
  style-only. A comment after a C macro, and spaces at the end of a folded YAML line, are no longer changes.
- **A generator of edits whose right answer is known (#401)** checks the engine in CI. It found the
  faults above. See [GENERATED_EDITS.md](docs/GENERATED_EDITS.md).
- **A moved list item is reported (#399).** Swapping two items in a JSON array, YAML sequence, TOML
  array or array of tables, or XML element gave no change, and beside another edit the review still
  said it was complete. Each moved item is now one `MOVE` that names it, such as "Move number('2')
  from position 2 to 1", where some YAML swaps gave up to six changes. An item shifted by an
  insertion is not a move. More than ten moves in one list are one change.
  An item that was also edited gives the edit and the move, if it has a unique identity such as an `id` or `name`.
- **SQL for Databricks, Spark and Snowflake is reviewed in detail (#398, registry #37).** Delta table
  clauses, `CLUSTER BY`, `OPTIMIZE ... ZORDER BY`, `COPY INTO`, `QUALIFY`, `PIVOT`, `UNPIVOT`,
  `TABLESAMPLE`, `VERSION AS OF`, `SELECT * EXCEPT`, paths such as `raw:a.b[1]` and `|>` pipes gave a
  vague change or a text comparison. Files of 200 statements are read too, where the limit was
  about 36. An unquoted table alias named `qualify` is no longer read. The forms still not read are
  in [LANGUAGE_INVARIANTS.md](docs/LANGUAGE_INVARIANTS.md#sql-that-is-not-read).
- SQL: renaming a column is one change. The selected term or comparison around it was also reported
  as deleted and inserted, and an `ORDER BY` column was reported twice.
- SQL: `INNER JOIN` and `JOIN`, `LEFT OUTER JOIN` and `LEFT JOIN`, `<>` and `!=`, `ORDER BY a ASC`
  and `ORDER BY a`, and `a AS x` and `a x` are `equivalent` (#382).
- T-SQL follows the same rules as SQL (#382): the spellings above are `equivalent`, and a table alias renamed
  everywhere is one change, "Rename alias 'x' -> 'p'". 52 harmless and 53 real edits are checked in both.
- JSON, YAML and TOML: reordering the keys of an object inside a list no longer gives false changes.
- YAML: `null`, `~` and an empty value are the same value, so changing one to another is
  `equivalent` (#399). `null` to `""` or `"null"` is still a change.
- C and C++: changing `#ifdef` to `#ifndef`, or `#elifdef` to `#elifndef`, is reported (#396,
  cpp-parser#9, registry #36). It was called style-only.
- Parsers follow registry #35. T-SQL finds a clause anywhere on a line and ignores keyword case
  (tsql-parser#14); TOML and YAML report a file they could not read in full as a parse error
  (toml-parser#5, yaml-parser#13); `Gemfile` and `Rakefile` are read as Ruby (ruby-parser#5).
- **A changed file with a syntax error no longer stops the whole Git review.** The other files are
  reviewed as usual. The broken one is served as a text comparison with
  `metadata.review_status = "not_reviewed"`, and is named with the parser's message in the review's
  `parse_errors`. It is left out of the cross-file analysis, which then reports `partial`. The
  review still stops when a guardrail protects a file that cannot be read, because the rule cannot
  be checked, and when a result is malformed. `diff` of a single file is unchanged.
- A file with a name no parser lists is compared much sooner. The engine loaded and asked every
  bundled parser first, about 11 seconds. A parser marked `names_complete` in the packaged list is
  no longer asked about a name it does not list. Parsers without the mark are asked as before.
  A host that keeps its own catalogue passes `wasm_dir` to `filename_selection_next`.
- SQL: changing only the letter case of keywords, or adding a comment, is no longer reported (#382).
  Changes made only of keywords now are: removing `NOT NULL`, `PRIMARY KEY` or `DISTINCT`, and
  `UNION ALL` to `UNION`, were called style-only. A renamed table alias is one change, "Rename alias
  'x' -> 'p'", where it was up to 13. Names, quoted identifiers and strings still compare exactly.
- Python: changing one method's signature no longer reports methods of the same name in other
  classes. Each was compared with the first one whose annotations differed, so a five-line edit to
  `click` gave 69 changes, most of them false `Change signature` and `Rename variable` reports; it now gives 4. Moving
  `...` or a one-line body up to the `def` line is no longer a signature change either.
- New live operation `impact`: the impact graph for the served refs, or for `old_ref`, `new_ref`
  and `depth` in the request. A host passes any request with a single answer to
  `live_handle_request`, so an operation added to core needs no change in the hosts. It replaces
  `live_handle_rename_check`, which was not in a release.
- The impact graph follows methods called on loop variables and items of a collection annotated with
  the class (`for p in self.params`), and on values assigned as `a or b` or `a if test else b` (#378).
- The impact graph follows methods and classes (#378), for `impact_graph`, `impact_review` and
  `intentumdiff impact`: methods through `self`, `super()`, inheritance, annotations and values made
  by calling a class; constructors through calls of their class; and classes that are deleted,
  renamed or moved. `not_followed` no longer has `not_a_top_level_function` and `class`;
  `affected_method_or_class` is now `affected_class_or_nested_function`.
- The impact graph can go past direct users (#378): `depth` on `impact_graph` and `impact_review`,
  `--depth` on `intentumdiff impact`. The default stays 1. **Edges name the function that is used
  in `used`, which was `changed`**, and have a `step`.
- New native CLI command `intentumdiff impact [REPO]` (#378): shows what else uses the functions a
  Git change deleted, renamed, moved or re-signed. Takes `--old`, `--new`, `--staged`,
  `--unpushed` and `--json`.
- New operation `impact_review` (#378): the impact graph for a Git change. The core reads the
  repository, works out the deleted, renamed and re-signed functions itself, and says where a
  renamed or moved one went. It takes the same refs as a review. `render_cli_impact` turns the
  graph into terminal text.
- Reading many files from Git at once no longer hangs. The requests were written in full before
  any answer was read, so a large batch filled both pipes and neither side could continue.
- New operation `impact_graph` (#378): given deleted, renamed or re-signed functions and the
  project's sources, it returns which declarations use them, on which lines and how that was
  established, as nodes and edges. It covers Python, top-level functions and direct users. A
  place that only shares the name is counted, never linked. Against Pyright on three packages it
  missed no use, and every use Pyright did not list was checked and is real. Evidence:
  `docs/evidence/2026-12-23-impact-graph/`; contract: `docs/C_ABI.md`.
- New live operation `rename_check`: after a rename, an editor sends what its language server
  answered about each place that still says the old name, and the engine decides which belong
  to a different symbol and which stay unconfirmed. It reads no files and runs no server.
- A function that is renamed and edited in the same change is reported as a rename plus the edit
  in Ruby, Kotlin, Swift and C, as it already was in the other languages checked. It used to be
  a deletion and an addition (an update in Ruby), because the matcher only recognised a
  parameter list directly under the function. The parameters must still be
  unchanged; a changed C++ qualifier such as `const` is reported next to the rename.
- LSP enrichment asks the language server about functions and types, not only parameters. The
  hover-target walk looked for `function_name` / `class_name` leaves, which no current parser
  emits; measured against real servers, Go had no targets at all and Python none that
  answered. Declarations are now recognised through the canonical vocabulary and hovered at
  their own name: answered targets on the playground examples go from 0 to 5 (Python), 0 to 5
  (Go) and 1 to 5 (Rust). Enrichment is still `intentumdiff index --lsp` only. Evidence:
  `docs/evidence/2026-12-23-lsp-hover-targets/`.
- `construct_kind` is right for two cases the playground sweep showed wrong: an Elixir `def` is
  `function` (was `call`) and `defmodule` is `class`, because the kind now looks at the word a
  macro call starts with; an SCSS `@include` is `call` (was `import`), and its description
  reads `Insert -> call('button-base')`. An SCSS `@mixin` is kind `function` and keeps
  `mixin_statement` in descriptions, since SCSS also has `@function`. `intentumdiff-ast` is
  pinned to `4424d39` (`main` after intentumdiff-ast#13).
- Descriptions name the kind of thing that changed in place of the grammar's node type, where
  the kind is the plainer word for the same thing: `Insert -> preproc_include('<stdbool.h>')`
  reads `Insert -> import('<stdbool.h>')`, and `method_declaration('add')` reads
  `function('add')`. On the playground examples 67 of 326 descriptions are reworded and those
  showing a grammar node type fall from 161 to 106. The grammar's word is kept where the kind
  would say less (`string_literal`, `select_item`) or mislead (an interface is not shown as a
  class), and a quoted label is never changed. **Anything that matches description text on a
  node type name must follow the new wording**; `old_node.node_type` and `new_node.node_type`
  are unchanged. Evidence: `docs/evidence/2026-12-23-kind-in-descriptions/`.
- A change's own old and new node carry a new fact, `construct_kind`: the node's kind in the
  canonical vocabulary (`call`, `assignment`, `parameter`, `binary_operation`, `literal`,
  `identifier`, `function`, `key_value`, ...), in the same words for every language. It is an
  enum only, absent where the vocabulary has no category, and set on the changed node, not its
  subtree. On the playground examples 202 of 326 changes carry it and changes with no facts at
  all fall from 276 to 122 (`docs/evidence/2026-12-22-construct-kind-fact`). Descriptions and
  grouping are unchanged. **Hosts that validate facts strictly must accept the new key**:
  intentumdiff-python's `NodeFacts` forbids unknown keys and needs the field before it pins
  this commit. Under `INTENTUMDIFF_TRACE_FACTS` the pass records itself as `kind` in
  `facts_trace`. `intentumdiff-ast` is pinned by commit (its `main` after #11 and #12), not by tag.
- A T-SQL select list is reported by its columns only. A column added beside a column edited
  (`SELECT a, b` -> `SELECT x.a, b, c`) is `Update select_item('a') -> select_item('x.a')` plus
  `Insert -> select_item('c')`; before, the insertion was dropped and a whole
  `Update select_clause(...)` repeated the column updates. In every language, a bare insertion
  or deletion inside a rewritten parent is no longer discarded because an unrelated sibling was
  already paired as its own update.
- A workspace review (live-server `review`) with a formatting-only Python file no longer
  fails as a whole with `native_review_uncertified: Rust batch did not complete every file`.
  The certified batch proves such a file style-only and declines it; the commit review now
  serves that proof per file as the same `generic.style_only_shortcut.source_equivalence`
  review the single-file live diff returns (live-server#24), alongside every other changed
  file, in all-Python and mixed-language workspaces. Any other declined file still fails the
  review closed.
- Typing a Groovy `def` method is one signature update
  (`Update signature method_declaration('greet'): 'def greet(name)' -> 'String greet(String name)'`)
  instead of a deleted `function_definition` plus an inserted `method_declaration`
  (groovy-parser#11). A type given to a `def` local or field is named:
  `Add type annotation 'int' to local_variable_declaration('int count = 1')`, not
  `Insert -> integral_type('int')`. Core's components follow registry `eb878efc` (registry #32).
- Windows ARM64 admits the registry #28 PowerShell component (`e665b329…`, PowerShell
  parser PR #10, plugin SDK v0.0.3-beta.1). That parser's CI compiled exactly those bytes on real
  Windows ARM64 with fuel-metered Wasmtime 48.0.7 (run #48259031545). The PR #9 and PR #5
  components stay admitted; every other PowerShell payload is still refused on that platform.
- HTML text inside an element whose end tag was omitted (`<p>foo<p>bar`, `<li>a`,
  `<td>x<td>y`, `<option>a<option>b`, an element still open at end of input) is the element's
  `text` child, exactly as for the explicitly closed form; editing it is a `MODIFICATION` of
  the text at the edited bytes instead of a style-only review (html-parser#4).
- A Markdown heading text edit (ATX or setext) is a `MODIFICATION` "Change section title"
  in a meaningful group, like LaTeX and AsciiDoc retitles (core #166), not a `REFACTORING`
  section rename. A setext underline swap (`===` ↔ `---`) is a `heading_level` change, as
  the ATX opening sequence already is; re-drawing the underline at another length is not
  (markdown-parser#4).
- Windows ARM64 admits the registry #20 PowerShell component (`b47cff15…`, PowerShell
  parser PR #9), which that parser's CI compiled on real Windows ARM64 with fuel-metered
  Wasmtime 48.0.7 (run #42994016353). The earlier PR #5 component stays admitted; every
  other PowerShell payload is still refused on that platform.
- Every served review now carries `completeness` (`complete` | `equivalent` | `incomplete`)
  and `incomplete` (core #252). Differing sources whose drafts were all suppressed without an
  equivalence proof are `incomplete`, never a clean review: the DTO keeps `changes=[]`, adds
  changed byte/line ranges and a core-authored report-a-bug `message` with a stable `reason`
  and `report_url`. Identical input is `complete`; proved style-only input is `equivalent`.
  Binding authors: render `incomplete.message` verbatim (see `docs/C_ABI.md`).
- An `incomplete` review now carries `incomplete.report = {title, body_markdown, truncated,
  issue_url, outline}`: a core-built, sanitised repro outline (core/language/plugin
  versions, node-kind skeletons and shapes, the passes that removed drafts, line/column
  offsets and byte sizes; identifiers as `id1…`, literals as type and length, comments
  dropped). `report_url` is the pre-filled GitHub issue URL, capped at 8000 bytes with
  deterministic truncation. Bindings MUST preview it and require explicit confirmation
  before opening the URL; core never sends anything.
- Member reorders inside JSON objects, YAML mappings and TOML tables are proved equivalent
  (`metadata.equivalence_proof = keyed_data.unordered_mapping_member_order`); duplicate or
  escaped keys, YAML anchors/aliases/tags and TOML arrays of tables decline the proof.
- A `number` leaf respelled to the same exact decimal (`9` → `9.0`, `1000` → `1e3`,
  `1E-2` → `0.01`) in JSON, ADF and Databricks is an equivalent respelling
  (`keyed_data.number_exact_decimal_respelling`): the pair leaves the review as an
  `IGNORED_STYLE` group showing both spellings as written, and a review it empties is
  `equivalent` with that `metadata.equivalence_proof` (`is_style_only=false`). Only strict
  RFC 8259 tokens within the plugin-sdk #36 exponent domain are proved; `1_000`, `0x10`,
  `+1`, `.5`, `01`, `-0` vs `0`, out-of-range exponents and number↔string edits stay
  meaningful. `apply_invariances` results now carry `equivalence_proof`.
- The certified native Python route ids operator leaves as dotted child-index paths
  (`x = 1`: `=` is `.1`, `1` is `.2`), the plugin SDK semantic-token contract the Python
  component now emits, instead of a native-only `<parent>.op<k>` that shifted every later
  sibling. The certified and a custom Python component route agree on node ids again
  (intentumdiff-python#346). Host recovery for components that still drop operators keeps
  its `.op<k>` names.
- A reference swap between variables that already exist (`max_depth -= 1` → `depth -= 1`,
  with both names still read) is a behaviour-changing MODIFICATION, never a
  `RENAME_VARIABLE` refactoring (core #316). A local binder or read counts as renamed only when
  its new name is new to the enclosing callable (or file) and the old name is gone from it;
  consistent renames to a fresh name are unchanged.
- A same-label MODIFICATION survives when an id-aligned inner node's own label changed. This
  covers JavaScript `augmented_assignment_expression`, which carries its target name in its
  label rather than in a leaf. Previously HumanEvalPack 06's JavaScript repair surfaced only as
  a column-shift MOVE of the literal `1` (core #316).
- Retitling a LaTeX section (`\section{Old}` → `\section{New}`) or an AsciiDoc section is a
  MODIFICATION ("Change section title …") in a meaningful group: the heading text is content,
  not a symbol, so it no longer carries a `RENAME_SYMBOL` refactoring claim (core #166). INI
  sections and code entities keep their rename handling.
- Incomplete input mid-edit (core #314): when a parser component returns its in-band error
  for a side, the live and native review declines with `fallback_code: "plugin_parse_error"`
  and keeps the parser's message (`plugin returned error (new): Empty semantic tree`).
  `source_fallback_diff(..., reason="plugin_parse_error")` keeps the edit as a parse error.
  New C ABI operation `plugin_parse_error_review` for bindings that host the parser
  themselves: core decides between that typed source fallback (with the parser's message
  and side) and a typed decline when `fallback_to_token_diff` is off.
  The eight assessment cases that used to report `literal enrich ... missing field id` now
  decline with the parser's own reason; the misleading decode error was removed in #280.
- Repeated resource blocks that share an identity key (two unlabelled `a { ... }` blocks,
  several `provider` blocks) are matched in order: the n-th occurrence on one side pairs with
  the n-th on the other (terraform-parser#4). Byte-identical Terraform no longer reports
  `Update attribute("x") -> attribute("x")`, and a real edit stays at its own block. Unique keys
  are unchanged. The external ledger's two Terraform provider cases now pass.
- The language assessment checks the completeness state; cases may pin
  `expected.completeness`.
- Add a source-pinned six-language external pilot, explicit admission ledger for
  all 74 routed IDs, independent control expectations and machine-readable results.
- Add an offline Rust public-API benchmark gate and exact installed-binding
  acceptance, separating semantic accuracy from parity and infrastructure failures.
- Add the core #268 schema-2 admission ledger (`tests/fixtures/external/admission/`), its
  validator and per-language scorecard (`scripts/external_ledger.py`), executed upstream-test
  witnesses (`scripts/humanevalpack_witness.py`), a deterministic ledger builder and a C ABI
  runner reusing `assess_languages.py`. First slice: 165 admitted HumanEvalPack and
  literal cases; scorecard in `docs/evidence/2026-11-17-external-scorecard/` with every
  registered ID (68 gaps) and four recorded failures. CI guards upstream_gold regressions.
- Admit the #262 SQL and data-platform family to the #268 ledger: PostgreSQL regression
  (`sql`), SqlScriptDOM (`tsql`), powerquery-parser (`m`) and Azure Data Factory samples
  (`adf`), plus utPLSQL seeds (`plsql`); 42 admitted cases witnessed by PostgreSQL 16.15,
  SQLite, ScriptDom and powerquery-parser (`scripts/data_family_witness.py`), with statement
  inventories for the parser-fidelity lane. SQLLogicTest and the ADF schema are blocked.
- Admit the #265 structured family: `yaml`, `json`, `toml`, `ini`, `proto` and `graphql`;
  1,926 admitted cases from pinned upstream suites (YAML Test Suite, JSONTestSuite, JSON
  Patch Tests, toml-test, CPython configparser, inih, buf breaking fixtures, graphql-js),
  witnessed by reference implementations (`scripts/acquire_structured_benchmarks.py`,
  `scripts/structured_family.py`). The W3C XML suite is a recorded blocked acquisition, so
  `xml` is BLOCKED in both lanes, never a gap or a pass.
- Admit the #263 web, markup and embedded family: `markdown`, `mdx`, `html`, `css`, `scss`,
  `vue`, `svelte`, `astro`, `latex`, `asciidoc` and `po`; 2,160 admitted cases from pinned
  upstream suites (CommonMark and GFM specs, WPT html5lib tree construction, css-parsing-tests,
  sass-spec, Svelte, Vue compiler-sfc and Astro compiler tests, MDX docs, Asciidoctor DocTest,
  polib fixtures, LaTeX2e documents), witnessed by reference renderers and compilers
  (`scripts/acquire_markup_benchmarks.py`, `scripts/markup_family.py`). `postscript` (licence)
  and `generic` (WikiAtomicEdits unreachable) are recorded blocked acquisitions.
- Admit the #267 build, configuration and infrastructure family: `dockerfile`, `hcl`,
  `gomod`, `gitignore`, `cmake`, `make` and `puppet`; 761 admitted cases from pinned
  upstream suites (BuildKit parser testfiles, HCL specsuite and Terraform testdata, x/mod
  and cmd/go testdata, git t0008, CMake RunCMake Syntax, GNU Make tests, puppet parser
  specs), witnessed by BuildKit, hclsyntax, `modfile.Parse`/`go mod edit -json`, git,
  CMake, GNU Make and puppet (`scripts/acquire_build_infra_benchmarks.py`,
  `scripts/build_infra_witness.py`, code module `family_267_build_infra.py`). IaC-Eval and
  Shipwright are recorded blocked acquisitions; `bash` and `powershell` are left to #266.
- The ledger builder merges family contributions in a fixed order: code modules under
  `scripts/external_families/`, then generated fragments under `admission/families/`. One
  parser-fidelity adapter judges `expected.parse` must-accept / must-reject claims and
  reference statement inventories; parser-fidelity rows score valid-acceptance and
  invalid-rejection rates, not change facts.
- One combined scorecard for the first slice, #262, #265, #263 and #267 (5,054 admitted
  cases: 4,129 passed, 906 failed, 19 unsupported; 40 IDs without a measured lane) in
  `docs/evidence/2026-11-17-external-scorecard/`, measured on the registry #21 components;
  the separate -265 and -267 runs are folded into it. It is the CI regression baseline, and
  CI also runs `structured_family.py build --check` and `markup_family.py build --check`
  before `build_external_admission.py --check`, which re-runs the #262 and #267 code modules.
- Consume the verified C/C++ component preserving character-literal payloads,
  prefixes, escapes and byte spans. Wider 0.0.3 acceptance remains open.

## Unreleased — v0.0.2 release candidate

- Preserve callable rename identity alongside independent body edits and statement
  reorders, including insertion of a sibling helper. Require unambiguous body and
  enclosing-scope evidence; keep meaningful body groups separate from rename groups.
- Add native and routed regression evidence for Python, plus public-wrapper
  JavaScript/TypeScript checks.
- Prefer exact source/body evidence for callable continuity, reject ambiguous positional
  fallbacks, and preserve Python decorator order through sibling insertion and formatting.
- Recognize bounded Python expression-to-helper extraction while retaining unrelated edits.
- Move active Python literal enrichment and tree-equivalence evaluation behind the C ABI;
  preserve UTF-8 source spans and literal whitespace. Limit CSS color equivalence to values.

- Preserve exact callable renames across parser signature shapes and opaque declarations,
  while retaining ambiguity protections. Keep nested CSS custom-property tokens meaningful.

## v0.1.0 — 2026-07-26

Initial import from the IntentumDiff monorepo (files-only; the monorepo remains the archive of
record). The complete engine: semantic diff pipeline across 69 languages, the stable C ABI
(`intentumdiff_call`), the native `intentumdiff` CLI, the index engine, and the four renderer
components. Engine pin suite 203/203.
