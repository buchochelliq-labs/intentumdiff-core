# External-benchmark scorecard, 2026-12-28

The 5,054 cases of the [November run](../2026-11-17-external-scorecard/README.md), on the engine and
the parsers that v0.0.3 is being built from (#380). How the cases were chosen, and what is blocked, is in the November page.
One expected result has changed since: a renamed HCL block label (`hcl-outputs-label`) may be reported as a rename, and not
only as an edit. **This does not certify any language.**

| Admitted external cases | November | Now |
|---|---:|---:|
| Real changes found | 617 of 666 | **666 of 666** |
| Harmless edits that were reported as a change, or not explained | 235 of 749 | 157 of 749 |
| Files read as the reference parser reads them | 2,995 of 3,618 | 3,465 of 3,618 |

- 34 of 75 languages have measured results. The other 41 have none.
- 12 more real changes are in files that the parser does not support. They get a text comparison, and
  are not counted above.
- 599 cases changed status: [status-changes.tsv](status-changes.tsv). 598 pass now. The other one,
  `runcmake-bracket1-bracket-to-quoted`, was not supported and now reports a harmless edit (`[==[1 ]==]` to `"1 "`).
- No case that passed in November fails now.

## The real changes that November missed

All 49 are found. 35 of them were called `equivalent`, which tells a reader that there is nothing to
look at. The benchmark now fails in CI if any real change is called that, whatever its class and whatever
the baseline says, unless the ledger links a known issue for the case. No case has one.

| Language | Case | November |
|---|---|---|
| astro | `astro-printer-044-text_edit` | called equivalent |
| astro | `astro-printer-045-text_edit` | called equivalent |
| cmake | `runcmake-commandspaces-argument-split` | called equivalent |
| cmake | `runcmake-string1-string-text` | called equivalent |
| gomod | `gomod-mod-replace-indirect` | called equivalent |
| html | `wpt-blocks-000-text_edit` | called equivalent |
| html | `wpt-blocks-001-text_edit` | called equivalent |
| html | `wpt-blocks-002-text_edit` | called equivalent |
| html | `wpt-blocks-003-text_edit` | called equivalent |
| html | `wpt-blocks-004-text_edit` | called equivalent |
| html | `wpt-blocks-005-text_edit` | called equivalent |
| html | `wpt-blocks-006-text_edit` | called equivalent |
| html | `wpt-blocks-007-text_edit` | called equivalent |
| html | `wpt-blocks-008-text_edit` | called equivalent |
| html | `wpt-blocks-009-text_edit` | called equivalent |
| html | `wpt-blocks-010-text_edit` | called equivalent |
| html | `wpt-blocks-011-text_edit` | called equivalent |
| html | `wpt-blocks-013-text_edit` | called equivalent |
| html | `wpt-blocks-014-text_edit` | called equivalent |
| html | `wpt-blocks-015-text_edit` | called equivalent |
| html | `wpt-blocks-016-text_edit` | called equivalent |
| html | `wpt-blocks-017-text_edit` | called equivalent |
| html | `wpt-blocks-018-text_edit` | called equivalent |
| html | `wpt-blocks-019-text_edit` | called equivalent |
| html | `wpt-blocks-020-text_edit` | called equivalent |
| html | `wpt-blocks-021-text_edit` | called equivalent |
| html | `wpt-blocks-022-text_edit` | called equivalent |
| html | `wpt-blocks-023-text_edit` | called equivalent |
| html | `wpt-domjs-unsafe-008-attribute_value` | called equivalent |
| html | `wpt-domjs-unsafe-009-attribute_value` | called equivalent |
| html | `wpt-domjs-unsafe-010-attribute_value` | called equivalent |
| javascript | `hep-js-06-repair` | described wrongly |
| json | `jpt-spec-tests-007` | no change named |
| json | `jts-y_number_real_capital_e-value-change` | called equivalent |
| latex | `latex-cfgguide-section_level` | described wrongly |
| latex | `latex-clsguide-historic-section_level` | described wrongly |
| latex | `latex-cyrguide-section_level` | described wrongly |
| markdown | `cm-0059-word_edit` | described wrongly |
| markdown | `cm-0080-word_edit` | described wrongly |
| markdown | `cm-0081-word_edit` | described wrongly |
| markdown | `cm-0083-word_edit` | described wrongly |
| markdown | `cm-0086-word_edit` | described wrongly |
| markdown | `cm-0089-word_edit` | described wrongly |
| markdown | `cm-0095-word_edit` | described wrongly |
| markdown | `cm-0141-word_edit` | described wrongly |
| python | `hep-python-06-repair` | described wrongly |
| scss | `sass-scss-composed-args-number_edit` | called equivalent |
| scss | `sass-scss-media-interpolated-number_edit` | called equivalent |
| scss | `sass-scss-media-nesting-number_edit` | called equivalent |

## What still fails

- **Harmless edits reported:** most in YAML (75, half of them "could not explain"), SCSS (23), PO (13) and Markdown (12).
- **Files not read as the reference does:** Puppet (38), JSON (19), Dockerfile (18), SCSS (16), Markdown and Protocol Buffers (12
  each). About half are valid files that get a text comparison, and the rest mostly invalid files that are accepted.

## Results per language

Passed out of executed, with November's number where it differs. `scorecard.md` has every suite and class.

| Language | Real changes found | Harmless edits left alone | Files read correctly |
|---|---:|---:|---:|
| adf | 2/2 | 2/2 | 2/2 |
| asciidoc | 19/19 | 22/22 | 68/68 |
| astro | 46/46 (was 44) | 14/14 | 238/238 |
| cmake | 4/4 (was 2) | 5/6 (was 4) | 99/108 (was 71) |
| cpp | 12/12 | 15/15 (was 14) | N/A |
| css | N/A | 6/6 | 24/24 |
| dockerfile | 3/3 | 3/3 | 18/36 |
| gitignore | 6/6 | 1/6 | 7/7 |
| go | 9/9 | 12/12 | N/A |
| gomod | 7/7 (was 6) | 4/9 | 137/139 |
| graphql | 25/25 | 25/25 | 46/46 |
| hcl | 9/9 | 7/10 | 57/62 (was 55) |
| html | 47/47 (was 21) | 78/78 (was 54) | 164/164 |
| ini | 6/6 | 7/7 | 9/9 |
| java | 12/12 | 15/15 | N/A |
| javascript | 12/12 (was 11) | 15/15 | N/A |
| json | 100/100 (was 98) | 40/44 (was 34) | 226/245 (was 97) |
| latex | 6/6 (was 3) | 3/6 | 9/9 |
| m | N/A | N/A | 2/9 |
| make | 4/4 | 3/4 | 64/70 |
| markdown | 58/58 (was 50) | 36/48 | 662/674 |
| mdx | 42/42 | 0/6 | 30/30 |
| po | 9/9 | 11/24 | 18/19 |
| proto | 93/93 | 24/24 | 173/185 |
| puppet | 3/3 | 4/4 | 213/251 |
| python | 12/12 (was 11) | 15/15 (was 14) | N/A |
| rust | 12/12 | 15/15 | N/A |
| scss | 37/37 (was 34) | 24/47 | 170/186 |
| sql | 6/6 | 6/6 (was 3) | 4/5 (was 3) |
| svelte | 9/9 | 34/35 | 86/90 |
| toml | 48/48 | 24/29 | 546/546 (was 270) |
| tsql | N/A | 5/5 (was 0) | 5/5 (was 1) |
| vue | 2/2 | 9/9 | 88/88 |
| yaml | 6/6 | 103/178 (was 65) | 300/303 (was 270) |

## How it was run

- Core `08b747b3`, with `crates/` clean. Library SHA-256 `65b2ac17…`.
- Parsers of registry `bdb92c76` (#41), each checked against its pinned SHA-256. Manifest `3ad1b883…`.
- Ledger SHA-256 `d63e7f45…`.
- `results.json` is the reviewed baseline for the CI gate, in place of November's.
