# `intentumdiff git --json`: output contract (v1)

This is the stable JSON contract for tools that consume the native CLI's review output, such as
desktop apps that bundle the binary. The machine-readable schema is
[`schemas/commit-diff.v1.schema.json`](schemas/commit-diff.v1.schema.json). The engine test
`commit_review_output_matches_the_published_v1_schema` (in
`crates/rust-core-host/src/unparsed_file_review_tests.rs`) checks a real mixed-language review
against it, so the schema and the engine cannot drift apart unnoticed.

```bash
intentumdiff git <repo> --json [--old <ref>] [--new <ref> | --staged | --unpushed] [--wasm-dir <dir>]
```

Two more commands print the same object for a project that git does not hold:

```bash
intentumdiff tree <old-folder> <new-folder> --json [--wasm-dir <dir>]
intentumdiff pairs [<list.json> | -] --json [--root <project-folder>] [--wasm-dir <dir>]
```

- **`tree`** reviews every file that differs between two folders. It leaves out `.git`, `.hg`, `.svn`
  and `.jj` and does not follow links. A file whose content is the same under another name is
  reported as renamed; a file that was renamed and edited is a deletion and an addition.
- **`pairs`** reviews the files its caller lists, in that order. The list comes from a file or from
  standard input (`-`, the default):

  ```json
  [{ "old_path": "model/a.mfl", "new_path": "model/a.mfl", "old": "/tmp/a-old.mfl", "new": "/work/a.mfl" },
   { "new_path": "model/b.mfl", "old": null, "new": "/work/b.mfl" }]
  ```

  `old_path` and `new_path` are the names to report; one is enough when the name did not change.
  `old` and `new` are files on disk. `null` is a file that was added or deleted. `--root` (default:
  the current folder) is where the guardrail policy and schemas are looked up.

`old_ref` and `new_ref` are the two folders for `tree`, and `old` and `new` for `pairs`. A file that is
not text is not reviewed. Both commands name each one on stderr (`not reviewed, not a text file: <path>`)
and still exit with `0`.

## Process contract

| Outcome | Exit code | stdout | stderr |
|---|---|---|---|
| Review produced | `0` | one pretty-printed JSON object: a **CommitDiff** | empty |
| Engine could not review | `1` | empty | `error: <message>` |

`--old` defaults to `HEAD` (or `HEAD~1` when `--new` names a commit). With no `--new`, the
working tree is reviewed, including untracked files that are not ignored.

A changed file that no parser in the bundle claims does **not** fail the review. It is reviewed
as text and marked `is_fallback: true` with `metadata.fallback_reason: "no_parser"` (see below).
Binary files are never part of the text review.

One changed file that cannot be reviewed does **not** fail the review either, in `git`, `tree` and
`pairs` alike. This is a file with too much broken syntax to be read in
part (see [Partial reviews](#partial-reviews)), one its parser gives up on, one over the size limit,
or one that is not UTF-8. The other files are reviewed and the exit code is `0`. The file stays in
`file_diffs` with `is_fallback: true`, its own `parse_errors` and `metadata.review_status:
"not_reviewed"`, and the top-level `parse_errors` holds `<path>: <reason>`. **A review whose top-level
`parse_errors` is not empty is not complete.** The entry holds a text comparison where one is possible.
Where it is not (not UTF-8, or over 4 MiB) `changes` is empty, `has_semantic_changes` is `true` and
`completeness` is `"incomplete"`.

The review still fails, with exit code `1`, when a guardrail rule protects such a file, because the
rule cannot be checked, and when the cause is not in the file: a listed file that is missing on disk,
a missing parser component, or an invalid policy.

## Stability rules

- **Stable** fields are listed below and in the schema. They keep their name, type and meaning
  within contract v1.
- Every object may carry **more** fields than listed. Consumers must ignore fields they do not
  know. Adding a field is not a breaking change.
- `metadata` objects (per file and per group) are **informational**: provenance, telemetry and
  engine diagnostics. Keys under `metadata` may change between releases, except the ones named
  below.
- `change_type` and `refactoring_kind` are open sets: parser plugins may add language-specific
  values. Handle unknown values as a generic change.
- A breaking change to a stable field ships as contract v2, with a new schema file.

## CommitDiff (top level)

| Field | Type | Meaning |
|---|---|---|
| `old_ref`, `new_ref` | string | The compared refs as resolved by the CLI (`""` = working tree, `":staged"`, `":unpushed"`). |
| `file_diffs` | SemanticDiff[] | One entry per changed file, in git's order. |
| `cross_file_changes` | CrossFileChange[] | Symbol moves and renames across files. For MetaForge (MFL) it holds moved blocks: `node_type` is the kind (`table`, `entity`), and the columns of a moved table are not listed again. |
| `guardrail_violations` | GuardrailViolation[] | Union of every file's violations. |
| `parse_errors` | string[] | `<path>: <reason>` for each file that was not reviewed (normally empty). |

## SemanticDiff (one file)

| Field | Type | Meaning |
|---|---|---|
| `old_filename`, `new_filename` | string | Repository-relative paths. `""` on the missing side of an addition or deletion. |
| `language` | string | Parser language id (`python`, `hcl`, `mfl`, …), or `generic` for a text review. |
| `changes` | Change[] | The reported changes, in presentation order. |
| `change_groups` | ChangeGroup[] | Review-level grouping of `changes`. |
| `has_semantic_changes` | bool | At least one change survived. |
| `is_style_only` | bool | The file changed, but only in formatting the language ignores. |
| `is_fallback` | bool | **true: this file has no semantic review.** Its changes are text-level. |
| `parse_errors` | string[] | Parse diagnostics for this file. Not empty when a part of it, or all of it, could not be read. |
| `guardrail_violations` | GuardrailViolation[] | Protected-setting violations in this file. |
| `completeness` | `"complete"` \| `"equivalent"` \| `"incomplete"` | Whether every source difference is accounted for. `equivalent`: the sources differ, but provably mean the same thing. `incomplete`: some source difference is not explained by any change, or a part of the file could not be read (see [Partial reviews](#partial-reviews)). `incomplete` can come with changes. Optional. |
| `incomplete` | object \| null | When `completeness` is `incomplete`: `reason`, `message`, `report_url`. `reason` is `unexplained_source_delta` or `unread_parts`; more may follow. Show `message` as it is. |
| `metadata.language_support` | object | How far the language has been measured: `level` is `measured`, `limited`, `unmeasured` or `text_comparison`. See [LANGUAGE_SUPPORT.md](LANGUAGE_SUPPORT.md). Optional. |
| `content_class` | string \| null | Coarse file classification. Optional. |
| `staging_status` | string | Working-tree reviews only (for example `"untracked"`). Optional. |
| `metadata.review_status` | string | Present when the file was not read whole: `partially_reviewed`, `not_reviewed` (nothing was read, `is_fallback` is true) or `text_only` (no parser for it). |
| `metadata.fallback_reason` | string | Present when `is_fallback`: `no_parser`, `no_parser_binary`, `parse_errors`, `plugin_parse_error`, `file_not_reviewable`, … |
| `metadata.semantic_contract` | string | Which engine path produced the review. Informational, but stable in name. |

### Partial reviews

A parser may not be able to read all of a file, because of a syntax error or a macro that its grammar
does not know. The rest is reviewed all the same, and the file says so:

- `completeness` is `incomplete` and `incomplete.reason` is `unread_parts`, with or without `changes`.
  `is_fallback` is `false`, `metadata.review_status` is `partially_reviewed`, and `parse_errors` names
  the lines.
- `incomplete.unread_parts` is `{"old": Position[], "new": Position[]}`: the parts of each version that
  could not be read.
- An edit in an unread part is a change whose nodes have the `node_type` `unparsed_source`. Its text is
  known, its meaning is not. An edit elsewhere that no node of the parser shows is listed the same way.
- `incomplete.source_ranges` lists the places that differ in a way that no change covers. They look like
  layout or comments, or only a bracket, comma or semicolon differs, but in such a file that is not
  proven to be harmless.
- The file is never `equivalent` and `is_style_only` is never `true`, even when `changes` is empty.
  When both versions are the same text, `completeness` is `complete` and `incomplete` is `null`.

When more than a quarter of the text of a version cannot be read, or a guardrail rule applies to the
file, it is refused as a whole, as before.

## Change

| Field | Type | Meaning |
|---|---|---|
| `change_type` | string | `ADDITION`, `DELETION`, `MODIFICATION`, `MOVE`, `REFACTORING`, `REORDER`, or a plugin-defined value. |
| `refactoring_kind` | string \| null | With `REFACTORING`: `RENAME_SYMBOL`, `RENAME_VARIABLE`, `CHANGE_SIGNATURE`, `EXTRACT_FUNCTION`, …. Anything starting `RENAME` is a rename. |
| `description` | string | Human-readable one-liner. Not for parsing. |
| `confidence` | number | 0–1. |
| `text_diff` | string \| null | Compact `[-old][+new]` character diff of a leaf edit. Optional. |
| `old_node`, `new_node` | Node \| null | The changed node on each side. `null` on the missing side. |

## Node

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Unique within its tree. Not stable across versions of a file: do not use as identity. |
| `node_type` | string | The parser's node kind (`block`, `assignment`, `function_definition`, …). |
| `label` | string | The node's identity token: a function name, an MFL qualified name (`kernel.users.email`), an HCL block address. |
| `position` | Position | **0-based** lines and columns: `start_line`, `start_col`, `end_line`, `end_col`. |
| `structural_hash` | string | Content hash of the subtree. |
| `children` | Node[] | Child nodes. |
| `parent_type` | string \| null | The enclosing entity's label, when the parser supplies it. Optional. |
| `facts` | object \| null | Privacy-safe structural facts (counts and enums only, such as `attribute_count`). Keys are informational. Optional. |

## ChangeGroup

| Field | Type | Meaning |
|---|---|---|
| `kind` | `MOVED_CODE` \| `REFACTORING` \| `MEANINGFUL_CHANGE` \| `IGNORED_STYLE` \| `NOISE_SUPPRESSED` | How a reviewer should read the group. `IGNORED_STYLE` and `NOISE_SUPPRESSED` are excluded from review. |
| `raw_change_indices` | int[] | Indices into this file's `changes`. May be empty (a suppression record owns no change). Range-check before dereferencing. |
| `old_labels`, `new_labels` | string[] | Labels of the grouped nodes. |
| `old_node_ids`, `new_node_ids` | string[] | Ids of the grouped nodes. |
| `confidence` | number | 0–1. |
| `rule_id` | string | The rule that formed the group. |
| `refactoring_kind` | string \| null | For `REFACTORING` groups. |

## CrossFileChange

| Field | Type | Meaning |
|---|---|---|
| `change_type` | `MOVE_TO_MODULE` \| `SPLIT_MODULE` \| `CROSS_FILE_RENAME` | |
| `symbol_name` | string | The qualified symbol. |
| `old_file` | string | Where it came from. |

Further fields (destination files, nodes) are present but not yet part of v1.

## GuardrailViolation

| Field | Type | Meaning |
|---|---|---|
| `rule_id` | string | Policy rule id. |
| `severity` | `important` \| `immutable` | `immutable` fails `--strict`. |
| `message` | string | Human-readable. |
| `file` | string | Repository-relative path. |
| `language`, `semantic_path` | string | Where the protected setting lives. Optional. |

## Example

A column rename in an MFL model (`attribute "display_name"` → `"full_name"`), abridged:

```json
{
  "old_ref": "base", "new_ref": "rename",
  "file_diffs": [{
    "old_filename": "model.mfl", "new_filename": "model.mfl", "language": "mfl",
    "has_semantic_changes": true, "is_style_only": false, "is_fallback": false,
    "completeness": "complete", "parse_errors": [], "guardrail_violations": [],
    "changes": [{
      "change_type": "REFACTORING", "refactoring_kind": "RENAME_SYMBOL", "confidence": 1.0,
      "description": "Rename block 'kernel.users.display_name' to 'kernel.users.full_name'",
      "old_node": {"id": "0.0.2.3", "node_type": "block", "label": "kernel.users.display_name", "…": "…"},
      "new_node": {"id": "0.0.2.3", "node_type": "block", "label": "kernel.users.full_name", "…": "…"}
    }],
    "change_groups": [{"kind": "REFACTORING", "raw_change_indices": [0], "refactoring_kind": "RENAME_SYMBOL", "…": "…"}],
    "metadata": {"…": "…"}
  }],
  "cross_file_changes": [], "guardrail_violations": [], "parse_errors": []
}
```

`intentumdiff file --json OLD NEW` prints a single **SemanticDiff** with the same contract.
