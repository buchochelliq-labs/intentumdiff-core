# Impact graph for JavaScript and TypeScript: accuracy against TypeScript

2026-12-28. For a sample of functions and methods in five projects, the uses `impact_graph` links were compared, by file and
line, with what TypeScript's language service returns for "find references". Changes were sent as `signature`. Import lines,
export lists and declarations were left out of TypeScript's side, since the graph does not list those for a signature change.
The public projects had no installed dependencies, for either side.

| Project | Files | Sample | Both | TypeScript only | Graph only | Time |
|---|---:|---:|---:|---:|---:|---:|
| intentumdiff-vscode (TypeScript) | 163 | 300 | 1,033 | 85 | 7 | 0.5 s |
| excalidraw `65d0ecd` (TSX, packages) | 811 | 302 | 1,670 | 124 | 363 | 3.7 s |
| prettier `63e44b6` (JavaScript modules) | 727 | 209 | 775 | 59 | 1 | 0.8 s |
| express `43fca52` (CommonJS) | 142 | 55 | 327 | 14 | 828 | 0.2 s |
| zustand `6fd8b39` (TypeScript) | 32 | 54 | 307 | 3 | 0 | 0.1 s |

Time is for the whole sample together, including parsing.

**TypeScript only, functions (37).** None is a use of the function that the graph should have linked:

- 17 are a function using itself, left out on purpose.
- 9 are lines that export it (`module.exports = View`), which a signature change does not affect.
- 6 are closing tags (`</Modal>`), whose opening tag is linked.
- 5 use what express returns, `request(app)`, and not `express` itself.

**TypeScript only, methods (248).** Of those looked at, most are one of:

- An object whose class is only inferred or comes from an untyped helper (`const { instance } = client()`, `h.app.scene`).
- A type written in JSDoc, which is most of prettier: `@param {AstPath} path`.
- Another class with the same interface. TypeScript lists `getChildren` of both tree views of the extension under each.

These count in `name_only_matches` and are never linked.

**Graph only (1,199).** 90 were read, picked at random within each project, and none was a wrong link. In express they go through
`require('..')`; 3 of the 45 read there are `express.raw`, `express.json` and `express.static`, which name the function without calling
it. In excalidraw they use its own packages, which TypeScript did not resolve in this setup.

## Real history

`impact_review` on the last commits that touch these languages, as they were merged:

| Project | Commits | Deleted or renamed | Edges from those | Changed signature | Edges from those | Median | Longest |
|---|---:|---:|---:|---:|---:|---:|---:|
| intentumdiff-vscode | 103 | 47 | 0 | 25 | 44 | 0.09 s | 0.4 s |
| excalidraw | 60 | 111 | 0 | 73 | 208 | 0.37 s | 6.6 s |
| prettier | 41 | 10 | 0 | 2 | 3 | 0.17 s | 1.8 s |

These commits were reviewed and tested, so an edge from something deleted would most likely be a false alarm. The first run had
some, and each cause was fixed: a declaration inside `declare global`, a function that `export *` now takes from another file, and a
local function of a class field taken for a method.

## Limits

- The grammar cannot read some valid TypeScript, such as a call signature with type parameters on a line of its own. Such a file is
  listed in `unread_files`. In the current sources that is 4 of 32 files in zustand, 5 of 811 in excalidraw, 1 of 727 in prettier, and none in
  the other two. If the changed file itself has one, its changes are not followed.
- The engine's library grows by 3 MB (32 to 35 MB).
