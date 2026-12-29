# Generated edits

`scripts/generated_edits.py` makes edits to real files, asks the engine to review them, and checks the
result (#401). The right answer comes from how each edit was made, so nobody has to judge the reviews.
It uses no network and no AI model.

| Edit | Example | The review must |
| --- | --- | --- |
| `real` | `<` to `<=`, `#ifdef` to `#ifndef`, `10` to `11`, `readonly` removed | report a semantic change |
| `harmless` | a comment, a blank line, wider spacing, a line break | report no semantic change |

It covers C, Go, Python, SQL, TypeScript and YAML.

## How an edit is checked first

An edit that gives an invalid file, or does not do what its kind says, is counted and dropped:

| Language | Check |
| --- | --- |
| C | `gcc` accepts the file, and the tokens differ only if the edit is `real` |
| Go | `gofmt` accepts the file, and the tokens differ only if the edit is `real` |
| Python | the syntax tree from `ast` differs only if the edit is `real` |
| YAML | the values that PyYAML loads differ only if the edit is `real` |
| SQL, TypeScript | none. An edit the engine's own parser cannot read is counted as `not_read` |

`gcc` checks one side of an `#if`, and `gofmt` checks syntax only, not types.

## SQL edits that are not read

With `--repository`, about 510 of 3,180 SQL edits are `not_read` (counted on 29 December 2026, seeds 1 and 2). None of
them is ordinary SQL:

| Cause | Edits (seed 1) |
| --- | ---: |
| T-SQL in a `.sql` file: `GO`, `@a \|\|= 1`, `MERGE` without `INTO` | 377 |
| PL/SQL in a `.sql` file: `:=`, `RETURN NUMBER IS` | 112 |
| The edit gives invalid SQL: `SET a <> 1`, `IS NOT FROM b`, `BETWEEN 1 OR 9` | 22 |

This repository has few everyday SQL files, so this run does not show which SQL the parser cannot read. The SQL
parser's README lists that.

## Run it

```bash
python scripts/generated_edits.py --parsers PARSERS --native-library LIBRARY --out build/generated-edits
```

`PARSERS` is a folder of parser components, as staged in `.github/workflows/external-benchmarks.yml`. The
samples in `tests/fixtures/generated_edits/seeds` are edited. `--repository` adds every file of up to 8 KB
in this repository. The same `--seed` gives the same edits. CI makes a short run on every pull request, and
a long one with a new seed every Saturday.

## When it fails

Failures are grouped by cause, such as `c keyword: ifdef -> ifndef missed`. For each cause, `failures/`
holds the shortest example, cut down to the lines that matter. To run those again after a fix:

```bash
python scripts/generated_edits.py --replay build/generated-edits/failures --parsers PARSERS --native-library LIBRARY --out build/replay
```

`tests/fixtures/generated_edits/known.json` lists the causes that are known and not fixed, each with its
reason. Only a cause that is not in the list fails the run. Remove a line when its cause is fixed.
