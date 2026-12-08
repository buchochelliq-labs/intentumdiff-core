# Reviewed 682-pass baseline from the 0.0.3 release candidate

CI now protects **682 passing cases across all 74 language IDs** in the unchanged
760-case inventory. Before, it protected 584. The [baseline JSON](2026-12-04-rc-language-baseline.json)
is a byte-for-byte copy of the language-assessment summary from the successful
`release/v0.0.3-rc` push run at `c90bb2d`. That is the core source shipped in
intentumdiff-python 0.0.3b3. The copy keeps every case identity, expected verdict, status and
diagnostic field.

All 584 passes from the [previous baseline](2026-11-08-merged-rc-language-baseline.md)
are still passes. That run's embedded `baseline_gate` records 0 regressions. The
status changes against the previous baseline are:

| Previous | Now | Cases |
| --- | --- | --- |
| failed | passed | 98 |
| invalid_result | bounded_incomplete_observation | 3 (`web-generic-incomplete`, `data_config.plsql.incomplete`, `data_config.tsql.incomplete`) |
| bounded_incomplete_observation | bounded_explicit_fallback | 4 (`data_config.cmake.incomplete`, `data_config.json.incomplete`, `data_config.json.external_incomplete`, `qsharp-incomplete`) |

The run's totals are 682 passed, 0 failed, 0 invalid results, 42 bounded incomplete
observations and 36 bounded explicit fallbacks. The four new fallbacks are incomplete
inputs. Their parsers now report lost-content recovery as a parse error (json-parser#7
and the cmake repairs) and no longer return a partial tree. Both statuses are allowed
outcomes for an incomplete input.

These are observed successes. They are not language certification. The coverage gaps listed in
[the assessment guide](../LANGUAGE_ASSESSMENT.md) and core #261/#268 remain open.

No fixture, oracle, inventory or validation rule changes in this refresh, and the
historical baselines stay unchanged.

An independent local replay agrees with CI on every case. It used the same fixtures and
components staged from the current lock, and the native library shipped in the
intentumdiff-python 0.0.3b3 wheel, which was built from core `1ef6183`. No file under
`crates/` differs between `1ef6183` and `c90bb2d`. It produced identical statuses for
all 760 cases.

## Provenance

| Evidence | Identity |
| --- | --- |
| Source branch | `release/v0.0.3-rc` |
| Exact source commit | `c90bb2d1a341cb57db1eec5880ce962fb3eeed00` |
| Source repository tree | `9103124bfcab89ae44dc1a8f1987983d0a7cc516` |
| Source `crates/rust-core-host` tree | `fbdffa13201ad7169349da4fd459d14f4023e4b5` |
| Collector `scripts/assess_languages.py` Git blob | `dcede31678e23817c0df7331ced52d8970985941` |
| Successful external correctness push run | [47329834578](https://github.com/buchochelliq-labs/intentumdiff-core/actions/runs/47329834578) |
| CI artifact name / ID | `external-source-correctness-linux` / `15839643172` |
| CI artifact archive SHA-256 | `e440ceda4f50bfa559b278695ff380b25392a1f61f3302a0b0718f7525c40042` |
| Retained assessment timestamp | `2026-12-04T12:04:21.839131+00:00` |
| This baseline / exact CI summary SHA-256 | `e611793dff54d0310be2ae6f966453e9bc8d2e4f5b86467bf5d5552f476ed33c` |
| Native C ABI SHA-256 | `be4c71eeb24524a93daf73deb49de3a0d90633a7faaca5f3b0b7b9effc24431f` |
| Registry source commit | `5a91639eb533ccb88fa544c1b73890fe54e50830` |
| Archive lock (`scripts/external_benchmark_inputs.lock.json`) SHA-256 | `ac9a6289337e145262ce28ece14517dc60cf043bf57b4b6d9ba74440096fe35e` |
| Fixed inventory SHA-256 | `37f27f7b6ea8c21b6f7af3f07a189d0c76d73ab8ea316f96eea20ef5559db4d7` |
| Staged parser manifest SHA-256 | `2192c70887bd9ea8adab3fabcc60e50220540965af339126df3d5d22f61992c4` |

The summary omits full reviews and parse trees, which remain in the CI artifact's raw
worker files. Historical absolute paths and timing values are retained as run
provenance, not as portable paths or acceptance criteria.

Use the command in [the assessment guide](../LANGUAGE_ASSESSMENT.md#gate-candidate-changes-against-the-reviewed-baseline)
with this JSON as `--baseline`.

## The 98 newly protected passes

- `abap-data-initializer`
- `abap-declaration-api`
- `asm-layout`
- `asm-ordinary-comment`
- `assemblyscript-unicode-payload`
- `data_config.adf.known_retry_policy`
- `data_config.adf.meaningful_1_value`
- `data_config.adf.meaningful_3_body`
- `data_config.adf.unicode_value`
- `data_config.databricks-workflow.known_base_parameter`
- `data_config.databricks-workflow.known_eof_identity`
- `data_config.databricks-workflow.known_notebook_payload`
- `data_config.databricks-workflow.meaningful_2_configuration`
- `data_config.databricks.known_base_parameter`
- `data_config.databricks.known_eof_identity`
- `data_config.databricks.known_notebook_payload`
- `data_config.databricks.meaningful_2_configuration`
- `data_config.dockerfile.known_crlf`
- `data_config.dockerfile.meaningful_3_body`
- `data_config.gitignore.known_leading_space`
- `data_config.graphql.known_hash_in_string`
- `data_config.graphql.known_inline_field_type`
- `data_config.graphql.known_operation_kind`
- `data_config.graphql.meaningful_2_type`
- `data_config.m.known_inline_let`
- `data_config.m.known_multiline_value`
- `data_config.m.unicode_value`
- `data_config.make.known_assignment_flavor`
- `data_config.plsql.known_no_final_newline`
- `data_config.plsql.safe_preservation`
- `data_config.sas.known_inline_statement`
- `data_config.sas.known_macro_default`
- `data_config.sas.known_proc_option`
- `data_config.tsql.meaningful_3_operator`
- `data_config.tsql.safe_preservation`
- `data_config.xml.known_text_whitespace`
- `data_config.xml.meaningful_3_significant_whitespace`
- `data_config.yaml.external_safe_preservation`
- `data_config.yaml.safe_preservation`
- `dynamic/bash/external-derived-edit`
- `dynamic/groovy/literal`
- `dynamic/groovy/operator`
- `dynamic/ocaml/language-feature`
- `dynamic/ocaml/spacing`
- `dynamic/perl/spacing`
- `dynamic/php/unicode-value`
- `dynamic/powershell/external-derived-edit`
- `dynamic/powershell/literal`
- `dynamic/reasonml/language-feature`
- `dynamic/reasonml/spacing`
- `kotlin-ordinary-comment`
- `odin-body-operator`
- `qsharp-body-operator`
- `qsharp-declaration-api`
- `qsharp-literal-value`
- `qsharp-quoted-comment-marker`
- `qsharp-unicode-payload`
- `swift-ordinary-comment`
- `vbnet-access-modifier`
- `vbnet-quoted-apostrophe`
- `wast-import-field`
- `wat-import-field`
- `web-asciidoc-image_alt`
- `web-asciidoc-include_filter`
- `web-astro-child_text`
- `web-astro-external-button-text`
- `web-astro-preservation`
- `web-astro-unicode`
- `web-html-pre_whitespace`
- `web-latex-class_option`
- `web-latex-external-article-option`
- `web-latex-package_option`
- `web-latex-same_line_environment`
- `web-latex-trailing_prose`
- `web-markdown-external-code-block-form`
- `web-markdown-external-heading-tab`
- `web-markdown-heading_level`
- `web-markdown-preservation`
- `web-mdx-boolean_prop`
- `web-mdx-export_value`
- `web-mdx-external-closing-heading-marker`
- `web-mdx-heading_level`
- `web-mdx-import_binding`
- `web-postscript-closing_line_body`
- `web-postscript-inline_procedure`
- `web-postscript-preservation`
- `web-svelte-head_script_src`
- `web-svelte-module_context`
- `web-svelte-preservation`
- `web-svelte-text`
- `web-svelte-unicode`
- `web-vue-external-scoped-color`
- `web-vue-external-scoped-css-formatting`
- `web-vue-inline_script`
- `web-vue-inline_template`
- `web-vue-script_src`
- `web-vue-style_scope`
- `web-vue-unicode`
