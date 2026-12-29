# IntentumDiff engine architecture

The architectural target is a **complete shared backend**, with every product surface a thin
binding over the [C ABI](C_ABI.md). The Python-first audit found duplicate literal enrichment
and tree-equivalence processing, now delegated to core; the audit is tracked in
[Python#54](https://github.com/buchochelliq-labs/intentumdiff-python/issues/54).
Overlapping implementations must be compared against explicit semantic expectations before
migration; neither implementation is automatically the correctness oracle.

## Pipeline

```
source pair ──► parse ──► SemanticNode trees ──► match ──► classify ──► finalize ──► SemanticDiff
```

1. **Parse.** Python is served by the certified native batch (tree-sitter in-process,
   `convert_cst`); every other language parses through its Wasm component parser (WASI p2,
   Component Model) loaded by the wasmtime host with fuel + memory limits.
2. **SemanticNode trees.** Parsers emit deterministic trees: `id` (dotted path), `node_type`,
   `label`, 0-based positions, structural hashes, and privacy-safe `NodeFacts` (counts/enums/
   flags — never source text) computed natively. Declarations in Python, Go, Java, C#,
   Kotlin, Swift, Rust and JS/TS also carry `visibility` (`public` | `internal` | `private` |
   `protected` | `special` | `unknown`; explicit modifiers where the language has them, naming
   conventions only where the language defines them — Python `_x`/`__x`/`__x__`, Go
   capitalisation — and `unknown` rather than a guess); a `body: "stub"` carries
   `stub_sentinel` (`pass` | `ellipsis` | `not_implemented` | `docstring_only` | `todo_macro` |
   `panic`). Rules: `crates/rust-core-host/src/declaration_facts.rs`.
3. **Match.** Hash-based subtree matching, entity anchoring, rename/move promotion, cross-file
   symbol/reference matching (via `index-engine-lib`, linked natively).
4. **Classify.** Each change becomes MEANINGFUL / REFACTORING / MOVED / IGNORED_STYLE / NOISE
   with a derived confidence and an intent description; invariance rules suppress
   known-equivalent rewrites; guardrail rules evaluate protected paths. Authoritative catalogue
   consolidation is tracked in [#39](https://github.com/buchochelliq-labs/intentumdiff-core/issues/39).
5. **Finalize.** Presentation passes (grouping, compaction, reorder suppression, per-language
   statement/keyed/resource profiles) produce the public `SemanticDiff`.

## Callable rename continuity

Existing entity identities are matched first. An unmatched callable can then establish
continuity across a rename when its signature is unchanged, its full enclosing named scope
agrees, its bodies have comparable sizes and shared concrete content, and the candidate is
unique in both directions. Similarity is symmetric; containment in an extracted helper alone
does not establish a rename. Ambiguous cases remain unpaired.

The rename changes the declaration name only. Body modifications remain separate changes;
positional whole-callable deletion/addition collapse cannot override declined ambiguity.
Exact body candidates use source spans as well as hashes: parser hashes can omit operators.
Insertion shifts use the established rename identity when distinguishing shifts from moves.
See the [reproduction and CLI evidence](evidence/rename-body-edit/README.md).

## Declarative block continuity

In block-structured config and schema languages (HCL, MFL), a block's label is its identity: a
Terraform address, a qualified column name such as `kernel.users.email`. A block counts as
*declarative* only when its label is a name; an anonymous body (`block` labelled `block`, HCL
`body`) belongs to whatever owns it. Rules: `crates/rust-core-host/src/declarative_blocks.rs`.

- **Rename** ([#339](https://github.com/buchochelliq-labs/intentumdiff-core/issues/339)): a
  block whose own name changed while its type, qualifying path and body did not is one
  `REFACTORING` / `RENAME_SYMBOL`. That holds whether the matcher paired the two blocks or left
  them as a deletion plus an addition. A body shared by several candidates is ambiguous and
  stays unpaired, and a block whose body changed is never a rename.
- **Move** ([#338](https://github.com/buchochelliq-labs/intentumdiff-core/issues/338)): a block
  that keeps its name and body under a different parent is one `MOVE`, including when
  path-qualified labels make its label change with the parent. A block moved *and* edited is a
  `MOVE` plus its edits, when a paired change links its old and new content. A named block's
  move is never discarded as `block` move noise.
- **Wrapper ownership:** when two named blocks are matched, their anonymous wrappers are matched
  to each other. They are never matched to an identical wrapper of another block, which used
  to report no-op `body -> body` moves and hide the real edit.
- **Reshaped values** ([#340](https://github.com/buchochelliq-labs/intentumdiff-core/issues/340)):
  a leaf value replaced by a value with children (`text` -> `varchar(512)`) is one
  modification. The new value's children are not separate additions.
- **Attributes** ([#341](https://github.com/buchochelliq-labs/intentumdiff-core/issues/341)):
  `attribute_count` counts the engine's keyed-pair vocabulary, nodes a parser marks
  `facts.shape == "pair"`, and labelled single-value bindings inside a named block. See
  [KEYED_PAIR_DECLARATION.md](KEYED_PAIR_DECLARATION.md).

Python decorator composition is ordered. Reorder evidence includes stationary surviving
decorators, so inserting another decorator cannot hide an existing swap. Inter-token spacing
is ignored without ignoring quoted values. Ambiguous changed decorators remain explicit edits.

Python expression extraction is conservative: one added, undecorated, unannotated module
helper must return the exact expression replaced in a continuing caller, with unchanged
arguments and surrounding context. Shadowed/duplicate names, side-effecting helper bodies,
and helpers defined after the caller are declined. This is structural recognition, not a
proof of arbitrary runtime equivalence.

The active invariance path already used Rust before this change; `analysis/invariances.py`
is a legacy comparison implementation, not a production fallback. Catalogue consolidation
remains separate work. Source enrichment uses zero-based UTF-8 byte columns. String and
character whitespace is data. CSS color equivalence only interprets complete values of known
color properties; selectors, strings, custom properties and complex value blocks remain data.

## Spaces in labels

Some parsers copy source text into a label. Before matching, `code_spacing.rs` turns each run of
blanks between two words into one space in those labels, only where the file, read from its start
with the string and comment rules of its language, shows that the run is code. A language needs an
entry in its table; without one, or after text the reader does not know, labels are compared as they
stand. `tests_extra_space.rs` puts one more space at every place of every corpus file and pins which
places are reported.

## Crate topology

| Crate | Role |
|---|---|
| `crates/rust-core-host` | the engine (this document); builds as **cdylib** (the C ABI) + **rlib** (in-process Rust consumers) |
| `crates/cli` | the native `intentumdiff` CLI — links the engine rlib, standalone `[patch]`/`[profile]` |
| `crates/index-engine-lib` | symbol/reference tables + cross-file diff, linked natively AND into the index Wasm component |
| `crates/index-engine`, `crates/*-renderer` | Wasm components (workspace members; SDK git dep) |
| `crates/patches` | vendored `[patch.crates-io]` crates (build-script stabilization) |

The root workspace holds the Wasm members; the engine and CLI are workspace-**excluded** so
their own `[patch]`/`[profile]` tables stay authoritative (cargo only honors patch tables in a
build's top-level manifest).

## Subsystems in the engine

Config (intentumdiff.yaml), the SQLite parse/diff cache + analytics store (stateless C-ABI
surfaces over warm path-keyed registries), the registry client validators (#88 controls),
git/VCS readers (git/hg/svn/p4 CLIs — no libgit2), the perceptual image diff, and the
live-diff/review/LSP protocol handlers consumed by
[intentumdiff-live-server](https://github.com/buchochelliq-labs/intentumdiff-live-server) and
[intentumdiff-lsp](https://github.com/buchochelliq-labs/intentumdiff-lsp).

## Test tiers

- **Tier A** — the engine pin suite (`cargo test` in `crates/rust-core-host`): 178 always-on
  pins + 25 `tier-c-wasm` certification tests that load staged parser components (default-on
  feature; CI runs `--no-default-features` until cross-repo component provisioning is wired;
  point `INTENTUMDIFF_TEST_WASM_DIR` at a dir of built components to run them anywhere).
- Component and binding tiers live in their own repos; the registry pins trusted artifacts.
