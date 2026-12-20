# MetaForge language baseline (688 passes, 75 languages)

CI now protects **688 passing cases across 75 language IDs** in a 767-case
inventory. Before, it protected 682 across 74. The new language is MetaForge
(`mfl`), with seven new probes. The [baseline JSON](2026-12-20-mfl-language-baseline.json)
is a byte-for-byte copy of the language-assessment summary from the core #364 CI run
at `0a0bbdf` (Actions run 50680802553). That is the release branch at `86d72c0`
plus the MetaForge inventory change.

That run's embedded `baseline_gate` shows one regression. It is not a lost pass: the
previous baseline had no `mfl` coverage, so the gate could not load it for the new
scope. Compared case by case with the
[previous baseline](2026-12-04-rc-language-baseline.md):

- All 682 previous passes are still passes.
- Six of the seven MetaForge probes pass. `data_config.mfl.incomplete` ends in a
  bounded explicit fallback, an allowed outcome for an incomplete input.
- One status changed: `assemblyscript-incomplete` went from bounded incomplete
  observation to `invalid_result` ("review could not explain the source delta").
  The same status is in every release-branch run since `bcdefeb` (core #346), whose
  new reshaped-value fold removed the lost `1` and left only a same-label statement
  update that a later pass drops. It was never a protected pass, so the gate allowed
  it. It stays visible here; the fold is corrected in this PR.

The run's totals are 688 passed, 0 failed, 1 invalid result, 41 bounded incomplete
observations and 37 bounded explicit fallbacks.

The MetaForge probes are handwritten regressions. MetaForge is first-party and has
no independent external corpus, so these are observed successes, not language
certification. No existing fixture, oracle or validation rule changes in this
refresh, and the historical baselines stay unchanged.
