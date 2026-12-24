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

Not measured: methods, classes and any other language.
