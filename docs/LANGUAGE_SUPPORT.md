# How well each language is measured

Every review says how far its language has been measured, in `metadata.language_support` (#385):

```json
"language_support": {
  "level": "measured",
  "real_changes": {"passed": 47, "executed": 47},
  "harmless_edits": {"passed": 78, "executed": 78}
}
```

| `level` | Meaning |
|---|---|
| `measured` | At least 10 real changes and 10 harmless edits from other projects were judged, and every real change was found. |
| `limited` | Some cases were judged, but fewer than that, or a real change was missed. |
| `unmeasured` | No case from another project was judged. The engine may do well here, but nobody has checked. |
| `text_comparison` | This review did not use the language's parser: it compared text. The language's numbers do not apply. |

- `real_changes` counts the edits that change what a file means, and how many of them were reported correctly.
- `harmless_edits` counts edits that do not, such as a different spelling of the same thing, and how many of them were
  left alone.
- Both are absent when nothing was judged.

The level is about the language. Whether *this* review explains *this* edit is `completeness`. A merge check could accept a
review that is `equivalent` in a `measured` language, and ask a person about the rest.

A level is not a certificate: the cases are the ones that could be taken from other projects. They come from the
[newest scorecard](evidence/2026-12-28-external-scorecard/README.md) through `scripts/language_support.py`, and CI fails
if anything below, or the data in the engine, is edited by hand.

<!-- language-support:start -->
Of 75 languages, 14 are `measured`, 20 have `limited` measurements and 41 are `unmeasured`.

| Language | Level | Real changes found | Harmless edits left alone | Files read correctly |
|---|---|---:|---:|---:|
| `adf` | limited | 2 of 2 | 2 of 2 | 2 of 2 |
| `asciidoc` | measured | 19 of 19 | 22 of 22 | 68 of 68 |
| `astro` | measured | 46 of 46 | 14 of 14 | 238 of 238 |
| `cmake` | limited | 4 of 4 | 5 of 6 | 99 of 108 |
| `cpp` | measured | 12 of 12 | 15 of 15 | none |
| `css` | limited | none | 6 of 6 | 24 of 24 |
| `dockerfile` | limited | 3 of 3 | 3 of 3 | 18 of 36 |
| `gitignore` | limited | 6 of 6 | 1 of 6 | 7 of 7 |
| `go` | limited | 9 of 9 | 12 of 12 | none |
| `gomod` | limited | 7 of 7 | 4 of 9 | 137 of 139 |
| `graphql` | measured | 25 of 25 | 25 of 25 | 46 of 46 |
| `hcl` | limited | 9 of 9 | 7 of 10 | 57 of 62 |
| `html` | measured | 47 of 47 | 78 of 78 | 164 of 164 |
| `ini` | limited | 6 of 6 | 7 of 7 | 9 of 9 |
| `java` | measured | 12 of 12 | 15 of 15 | none |
| `javascript` | measured | 12 of 12 | 15 of 15 | none |
| `json` | measured | 100 of 100 | 40 of 44 | 226 of 245 |
| `latex` | limited | 6 of 6 | 3 of 6 | 9 of 9 |
| `m` | limited | none | none | 2 of 9 |
| `make` | limited | 4 of 4 | 3 of 4 | 64 of 70 |
| `markdown` | measured | 58 of 58 | 36 of 48 | 662 of 674 |
| `mdx` | limited | 42 of 42 | 0 of 6 | 30 of 30 |
| `po` | limited | 9 of 9 | 11 of 24 | 18 of 19 |
| `proto` | measured | 93 of 93 | 24 of 24 | 173 of 185 |
| `puppet` | limited | 3 of 3 | 4 of 4 | 213 of 251 |
| `python` | measured | 12 of 12 | 15 of 15 | none |
| `rust` | measured | 12 of 12 | 15 of 15 | none |
| `scss` | measured | 37 of 37 | 24 of 47 | 170 of 186 |
| `sql` | limited | 6 of 6 | 6 of 6 | 4 of 5 |
| `svelte` | limited | 9 of 9 | 34 of 35 | 86 of 90 |
| `toml` | measured | 48 of 48 | 24 of 29 | 546 of 546 |
| `tsql` | limited | none | 5 of 5 | 5 of 5 |
| `vue` | limited | 2 of 2 | 9 of 9 | 88 of 88 |
| `yaml` | limited | 6 of 6 | 103 of 178 | 300 of 303 |

**Unmeasured:** `abap`, `asm`, `assemblyscript`, `bash`, `c`, `clojure`, `csharp`, `dart`, `databricks`, `databricks-workflow`, `dax`, `delphi`, `elixir`, `generic`, `groovy`, `haskell`, `kotlin`, `lua`, `mfl`, `ocaml`, `odin`, `perl`, `php`, `plsql`, `postscript`, `powershell`, `qsharp`, `r`, `reasonml`, `ruby`, `sas`, `scala`, `squirrel`, `swift`, `tsx`, `typescript`, `vbnet`, `wast`, `wat`, `xml`, `zig`.
<!-- language-support:end -->
