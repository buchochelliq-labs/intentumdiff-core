# IntentumDiff

[![CI](https://github.com/buchochelliq-labs/intentumdiff-core/actions/workflows/ci.yml/badge.svg)](https://github.com/buchochelliq-labs/intentumdiff-core/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Rust 1.95](https://img.shields.io/badge/rust-1.95-orange.svg)](https://www.rust-lang.org/)

**Semantic code review: detect intent, moves, refactorings, and style changes.**

IntentumDiff diffs code by *meaning*, not lines. It parses both sides into semantic trees,
matches and classifies every change (meaningful / refactoring / moved / style-only /
noise), derives risk, and explains *why* — across 70+ languages and formats, from Python
and TypeScript to Terraform, SQL dialects, and Markdown.

This repo is the **engine** — the complete shared backend. Every product surface (the
Python package, the VS Code extension, the native CLI, future Go/Java bindings) is a thin
binding over the code here: bindings do zero functional work.

![A rename, a changed signature and three behavior edits in one file, told apart](docs/media/cli-review.png)

It also follows a change to the code it affects, including files the change did not touch
(Python, JavaScript and TypeScript):

![A renamed function: one import that will fail and three more places to check](docs/media/cli-impact.png)

Both are recordings of the released Python package, which is a thin layer over this engine.
[tools/record-demo](tools/record-demo/README.md) regenerates them.

A coding agent can ask the same questions: `intentumdiff mcp` is a
[Model Context Protocol](https://modelcontextprotocol.io) server that only reads. See [MCP.md](docs/MCP.md).

## How accurate it is

On 5,054 cases taken from other projects' test suites, it finds all 666 real changes, and reports 157 of 749
harmless edits as changes it should have left alone. The
[newest scorecard](docs/evidence/2026-12-28-external-scorecard/README.md) lists everything that still fails.

<!-- language-support:start -->
Of 75 languages, 14 are `measured`, 20 have `limited` measurements and 41 are `unmeasured`.
<!-- language-support:end -->

Every review names the level of its language. [LANGUAGE_SUPPORT.md](docs/LANGUAGE_SUPPORT.md) explains the levels
and lists every language.

## What lives here

```
crates/rust-core-host/   the engine: CST -> SemanticNode conversion, tree diff, NodeFacts,
                         finalize/review, guardrails, cross-file, config, cache, registry
                         client, git/VCS readers, perceptual asset diff. Builds as a cdylib
                         exposing the stable C ABI (intentumdiff_call) + an rlib for
                         in-process Rust consumers.
crates/cli/              the native `intentumdiff` CLI (clap) — drives the engine in-process.
crates/index-engine/     the symbol/reference indexing Wasm component (+ index-engine-lib,
                         also linked natively by the engine for cross-file diffs).
crates/*-renderer/       the terminal / patch / html / llm renderer Wasm components.
crates/patches/          vendored [patch.crates-io] crates the build graph needs.
```

Parsers are separate Wasm-component repos (one per language) built on
[intentumdiff-plugin-sdk](https://github.com/buchochelliq-labs/intentumdiff-plugin-sdk) and
registered in [intentumdiff-registry](https://github.com/buchochelliq-labs/intentumdiff-registry)
— the root of trust that pins every official component to a commit + SHA-256 checksums.

## The language boundary

One stable C ABI: `intentumdiff_call(name, args_json) -> json envelope` (+ `intentumdiff_free`).
Any language binds it — the Python package does so via ctypes; the CLI and the native
live-server link the engine directly as Rust. The engine has no Python (or any host
language) dependency.

## Build

The 0.0.3 [external correctness benchmark guide](docs/EXTERNAL_BENCHMARKS.md)
documents the shared corpus, per-language admission ledger and required Linux gate.

```bash
# the engine (native)
cd crates/rust-core-host && cargo test          # engine pins
cargo build --release                            # the cdylib + rlib

# the CLI
cd crates/cli && cargo build --release           # -> target/release/intentumdiff

# the Wasm components (index engine + renderers)
cargo build --release --target wasm32-wasip2     # from the repo root workspace
```

Toolchain: Rust **1.95.0** (pinned in CI); `wasm32-wasip2` for components.

A project without git can be reviewed from two folders (`intentumdiff tree old new`) or from a list of
file pairs that its own version control supplies (`intentumdiff pairs`).

Tools that consume `intentumdiff git --json` should code against the versioned output contract
in [docs/CLI_JSON_SCHEMA.md](docs/CLI_JSON_SCHEMA.md).

## Provenance

Migrated files-only (no history) from the IntentumDiff monorepo
(`buchochelliq-labs/intentumdiff`), which remains the archive of record. The
`.claude/skills/` directory carries the engine development skills.

License: MIT.
