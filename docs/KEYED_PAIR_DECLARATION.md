# Design note: letting a parser declare its keyed pairs

Status: engine side implemented in core; SDK side proposed. Tracking: core #341. The plugin
SDK issue is not filed yet; its text is the "Proposed SDK change" section below.

## Problem

`NodeFacts` for declarative blocks (`attribute_count`, `nested_block_count`) and keyed
structures (`shape`, `value_kind`, `nesting`) are derived from a fixed node-type vocabulary in
`crates/rust-core-host/src/node_facts.rs`: `attribute` for HCL, and
`block_mapping_pair | flow_pair | pair | setting | table | inline_table` for the mapping
formats. A third-party parser that names its bindings anything else is invisible to it. The
Metaforge MFL plugin emits `assignment` nodes (`type = text` inside
`attribute "email" { … }`), so every MFL block reported `attribute_count: 0`.

Growing the vocabulary by adding each plugin's type names does not scale and collides
across grammars: `assignment` is also a Python statement, and Python bodies are `block`
nodes too.

## What the engine does now (no contract change)

`declarative_blocks::is_block_attribute(block, child)` counts a child as one of a block's
attributes when any of these holds, strongest first:

1. **Engine vocabulary**: `attribute`, or a keyed-pair type above.
2. **Parser declaration**: the node arrives with `facts.shape == "pair"`. That is the same
   fact the engine already derives for its own keyed pairs, so one fact means one thing
   whoever produced it. The engine's `facts` field is an open JSON object and enrichment
   merges without overwriting, so a plugin-supplied value survives.
3. **Structure**: inside an *identity-labelled* block (a `block`/`resource`/`body` whose
   label is a name, not its own type name and not empty), a non-block child that is labelled
   with its key and carries exactly one value child. That is the grammar-independent shape
   of `key = value`. The identity-label guard is what keeps code out: a Python body is
   `block` labelled `block`, so its `assignment` statements are never counted.

Rule 3 makes MFL work today with no plugin change. Rule 2 is the explicit channel for shapes
rule 3 cannot see, such as a binding with several value children, or a keyed pair outside a
block.

## Why not a WIT change

Options considered:

| Option | Contract impact | Verdict |
|---|---|---|
| A. `NodeFacts.shape` (optional) in the SDK's `SemanticNode` | none to WIT: the tree crosses as a JSON string. Additive optional serde field: old engines ignore it, old plugins omit it | **chosen** |
| B. New WIT export `keyed-pair-node-types: func() -> list<string>` on `parser` | breaks every existing component (a new required export of `intentdiff:plugin@1.0.0`) or needs a `@1.1.0` world plus host dual-loading | rejected |
| C. A `keyed_pair_node_types` field in `parser_manifest.json` | host-side only, but the manifest is written by whoever stages the bundle, not the plugin author, so it drifts from the binary | rejected |
| D. Keep adding type names to the engine vocabulary | collides across grammars (`assignment`) | rejected |

## Proposed SDK change (intentumdiff-plugin-sdk)

In `crates/sdk/src/tree.rs`, add to `NodeFacts`:

```rust
/// Structural role of a keyed node, when the parser knows it: "pair" for a key/value
/// binding (`key = value`, `key: value`), "container" for a node that holds pairs.
/// Same vocabulary the engine derives for YAML/JSON/TOML/INI. Shape only: never a key
/// name or value.
#[serde(skip_serializing_if = "Option::is_none")]
pub shape: Option<String>,
```

plus a builder helper (`SemanticNodeBuilder::keyed_pair()`), and documentation that facts
are no longer "definition nodes only". This is a minor SDK release (v0.1.x → v0.2.0 if the
struct is constructed by value anywhere, since adding a field to a public struct without
`#[non_exhaustive]` breaks struct-literal construction; `NodeFacts::default()` users are
unaffected). WIT stays `intentdiff:plugin@1.0.0`.

Until that ships, a plugin can emit the fact by post-processing its JSON output.

## Privacy

Unchanged: `shape` is an enum and `attribute_count` a count. No key names or values enter
facts.
