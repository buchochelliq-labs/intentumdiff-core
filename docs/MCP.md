# IntentumDiff for coding agents

`intentumdiff mcp` lets an agent ask what a change does and which code it breaks. It is a
[Model Context Protocol](https://modelcontextprotocol.io) server over standard input and output. The agent's program starts it.

It only reads. It has no tool that writes a file or runs a command, it uses no network, and it answers about one project: the
folder it was started with.

## Set it up

Most programs take a configuration like this one:

```json
{
  "mcpServers": {
    "intentumdiff": {
      "command": "intentumdiff",
      "args": ["mcp", "/path/to/project"]
    }
  }
}
```

Without a folder it uses the one it is started in. `--wasm-dir` says where the parsers are, as for the other commands.

## Tools

| Tool | Answers | Arguments |
| --- | --- | --- |
| `review_changes` | What does this Git change do, file by file? | `old`, `new`, `file` |
| `review_edit` | What changes between these two versions of one file? | `path`, `old_text`, `new_text` |
| `find_broken_uses` | Which code still uses what the change deleted, renamed, moved or gave other parameters? | `old`, `new`, `depth` |
| `find_uses` | What uses this function, method or class now? | `file`, `name`, `depth` |

- `old` and `new` are Git refs. Without them, the working tree is compared with `HEAD`, new files included. `:staged` and `:unpushed`
  work as `new` too. With a commit as `new`, `old` is `HEAD~1` unless given.
- `depth` is 1 for direct users, 2 to add the users of those, and so on, up to 20.
- Lines count from 1.

`find_broken_uses` and `find_uses` cover Python, JavaScript and TypeScript, with the limits listed under `impact_review` in
[C_ABI.md](C_ABI.md). An empty list does not prove that nothing uses the code.

The answers are short text, because an agent has limited room. At most 60 files, 25 changes in a file and 100 uses are listed, fewer files when their
changes are long, and the answer says when there are more. It also names changed files that are not text, and says when uses may be missing. `intentumdiff git --json` and `intentumdiff impact --json` give everything.

A tool that cannot answer says why, with `isError` set, so that the agent can correct its question.

## Protocol versions

`2026-07-28`, where each request names its version, and `2025-11-25`, `2025-06-18`, `2025-03-26` and `2024-11-05`, which open with
`initialize`.
