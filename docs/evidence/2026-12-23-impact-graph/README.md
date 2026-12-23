# Impact graph: accuracy against Pyright

2026-12-23. For a sample of top-level functions in three packages, the uses `impact_graph` links
were compared with what Pyright's language server returns for "find references" on the same
function. Changes were sent as `signature`. Import lines were left out of Pyright's side, since
the graph lists those only for deleted and renamed functions.

| Package | Files | Functions | Both | Pyright only | Graph only | Time |
|---|---:|---:|---:|---:|---:|---:|
| rich | 100 | 93 | 212 | 13 | 29 | 0.16 s |
| click | 17 | 88 | 191 | 26 | 5 | 0.05 s |
| intentumdiff (Python) | 77 | 100 | 206 | 22 | 0 | 0.13 s |

Time is for all the functions together, including parsing.

**Pyright only (61).** Read one by one, none is a use the graph should have linked:

- 27 are names listed in `__all__`, which a signature change does not affect.
- 30 are the function's own other declarations (`@overload`, or one per platform branch).
- 2 are a function mentioning itself, left out on purpose.
- 2 are a parameter `echo` in `getchar(echo)`, unrelated to `click.echo`.

**Graph only (34).** All are real uses:

- 30 are in Windows-only code, which Pyright skips on Linux.
- 4 call the function through an import alias (`from .markup import render as render_markup`).

**Name-only matches.** 374 places used the name as an attribute of something unknown
(`cart.total()`). An earlier prototype offered 353 such places as possible uses; Pyright tied
none of them to the function. They are therefore counted and never linked.

**Scale.** 5,365 files (79 MB, the Python 3.13 standard library and installed packages), one
widely used function (`textwrap.dedent`): 2.0 s, 165 edges, every file parsed.

Not measured: deleted and renamed functions on real history, methods, and any other language.
