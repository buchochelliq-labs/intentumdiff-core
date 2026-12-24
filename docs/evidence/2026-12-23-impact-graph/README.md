# Impact graph: accuracy against Pyright

2026-12-23. For a sample of top-level functions in three packages, the uses `impact_graph` links
were compared with what Pyright's language server returns for "find references" on the same
function. Changes were sent as `signature`. Import lines were left out of Pyright's side, since
the graph lists those only for deleted and renamed functions.

| Package | Files | Functions | Both | Pyright only | Graph only | Time |
|---|---:|---:|---:|---:|---:|---:|
| rich | 100 | 93 | 212 | 13 | 31 | 0.16 s |
| click | 17 | 88 | 191 | 26 | 5 | 0.05 s |
| intentumdiff (Python) | 77 | 100 | 206 | 22 | 2 | 0.13 s |

Time is for all the functions together, including parsing.

**Pyright only (61).** Read one by one, none is a use the graph should have linked:

- 27 are names listed in `__all__`, which a signature change does not affect.
- 30 are the function's own other declarations (`@overload`, or one per platform branch).
- 2 are a function mentioning itself, left out on purpose.
- 2 are a parameter `echo` in `getchar(echo)`, unrelated to `click.echo`.

**Graph only (38).** All are real uses:

- 30 are in Windows-only code, which Pyright skips on Linux.
- 8 call the function through an import alias (`from .markup import render as render_markup`).

**Name-only matches.** 374 places used the name as an attribute of something unknown
(`cart.total()`). An earlier prototype offered 353 such places as possible uses; Pyright tied
none of them to the function. They are therefore counted and never linked.

**Scale.** 5,365 files (79 MB, the Python 3.13 standard library and installed packages), one
widely used function (`textwrap.dedent`): 2.0 s, 165 edges, every file parsed.

## Real history

`impact_review` over the last 150 non-merge commits of intentumdiff-python that touch Python:
141 functions deleted, 7 renamed, 14 re-signed.

- **Deleted and renamed:** no edges. The commits were already reviewed and tested, so an edge
  here would most likely have been a false alarm.
- **Re-signed:** 24 edges to their users.
- **Time:** median 0.05 s a commit, at most 2.8 s.
- **Not followed:** 36 changed methods and 8 classes, reported in 14 commits marked `partial`.

This checks for false alarms, not for missed breakage: that rests on the comparison above, which
uses the same resolution, and on unit tests.

## Going further than direct users

`click` with two changed functions: 14 edges at depth 1, 39 at depth 2 and 43 at depth 3, where the
trail ends. Each took 0.2 to 0.3 s. At depth 3, 17 of the affected nodes were methods or nested
functions, whose own users are not looked for, so the real reach is larger. Depth 1 gave the same
answer as before this was added on all 150 commits above.

## Methods

2026-12-24. The same comparison for every method that is not a `__special__` one: all 283 in click
and 382 in intentumdiff, and 503 in rich. Overloads count once.

| Package | Methods | Both | Pyright only | Graph only | Time |
|---|---:|---:|---:|---:|---:|
| rich | 490 | 1,108 | 251 | 162 | 0.6 s |
| click | 269 | 316 | 51 | 3 | 0.2 s |
| intentumdiff (Python) | 382 | 377 | 85 | 1 | 0.4 s |

The functions measured above gave the same counts as before, except that rich has 11 more uses only
the graph finds, each through a second name for a function (`_cell_len = cell_len`).

**How the method was called.** Found, of those Pyright lists:

| Form | Found |
|---|---:|
| `self` and `cls` | 724 of 728 |
| a parameter annotated with the class | 221 of 221 |
| the class itself | 189 of 190 |
| a variable assigned `Class(...)` | 131 of 132 |
| `super()` | 27 of 27 |

**Pyright only (387).** These are mostly loop variables whose class follows from a container's
(`for param in self.params`), variables narrowed by `isinstance`, and attributes assigned a choice
(`self.console = console or get_console()`). 36 are the method's own other declarations (overloads
and property setters), which are not uses. The rest are real uses the graph does not find.

**Graph only (166).** Read one by one, all are real uses: 92 are in Windows-only files and 1 in a
Windows-only branch, which Pyright skips on Linux, and 73 go through a second name
(`get_style = console.get_style`).

**Real history.** The last 150 commits of intentumdiff-python again: 23 methods and 8 classes
deleted, 3 methods renamed and 9 re-signed. As before there was no edge for anything deleted or
renamed, so no false alarm. The 9 re-signed methods have 55 edges. All 150 commits are now
`complete`. Median 0.08 s a commit, at most 5.4 s.

## Loops and choices

2026-12-24. The same methods after following loop variables, items of annotated collections, and
values assigned as `a or b` or `a if test else b`.

| Package | Both | Pyright only | Graph only |
|---|---:|---:|---:|
| rich | 1,164 | 195 | 162 |
| click | 326 | 41 | 3 |
| intentumdiff (Python) | 418 | 44 | 2 |

1,908 of 2,188 are found, from 1,801. Two uses only the graph finds are new, one of them of a
function; both are real. The 150 commits give the same edges as before.

Not measured: constructors, special methods and any other language.
