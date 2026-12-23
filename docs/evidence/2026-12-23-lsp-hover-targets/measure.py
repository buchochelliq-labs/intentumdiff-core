"""Measure what real language servers return for the playground examples.

For each language: run today's enrichment (hover on the engine's chosen targets), then probe
what else the server knows about the same file: document symbols, and references for the first
few hover targets. Records counts, samples and wall time. Read-only against the servers.
"""
import asyncio
import json
import os
import shutil
import sys
import tempfile
import time
import urllib.request

from intentumdiff.lsp.client import AsyncLspClient
from intentumdiff.lsp.enricher import TypeEnricher
from intentumdiff.lsp.servers import KNOWN_SERVER_SPECS
from intentumdiff.rust_core import collect_lsp_hover_targets

BASE = "http://127.0.0.1:7235"
EXT = {"python": "py", "typescript": "ts", "javascript": "js", "go": "go", "rust": "rs"}
LANG_ID = {"python": "python", "typescript": "typescript", "javascript": "javascript", "go": "go", "rust": "rust"}
SCAFFOLD = {
    "go": {"go.mod": "module example\n\ngo 1.21\n"},
    "rust": {"Cargo.toml": '[package]\nname = "example"\nversion = "0.1.0"\nedition = "2021"\n\n[[bin]]\nname = "example"\npath = "main.rs"\n'},
    "typescript": {"tsconfig.json": '{"compilerOptions": {"strict": true}}\n'},
}


def example(lang):
    return json.load(urllib.request.urlopen(f"{BASE}/example/{lang}"))


def config_for(lang):
    from intentumdiff.lsp.config import LspServerConfig
    return LspServerConfig.stdio(*KNOWN_SERVER_SPECS[lang].command)


async def measure(lang, differ):
    out = {"language": lang, "server": " ".join(KNOWN_SERVER_SPECS[lang].command)}
    src = example(lang)["new"]
    work = tempfile.mkdtemp(prefix=f"lspm-{lang}-")
    for name, text in SCAFFOLD.get(lang, {}).items():
        open(os.path.join(work, name), "w").write(text)
    path = os.path.join(work, f"main.{EXT[lang]}")
    open(path, "w").write(src)
    uri = "file://" + path
    node, _ = differ.parse(src, path)
    targets = collect_lsp_hover_targets(node, src)
    out["hover_targets"] = len(targets)
    client = AsyncLspClient(config_for(lang), timeout=float(os.environ.get("LSP_TIMEOUT", "20")), root_uri="file://" + work)
    t0 = time.time()
    try:
        await client.start()
        out["start_seconds"] = round(time.time() - t0, 2)
        # Some servers index after start; give them a moment so results are their best.
        await client.did_open(uri, LANG_ID[lang], src)
        await asyncio.sleep(float(os.environ.get("LSP_WARMUP", "3")))
        t1 = time.time()
        hovers = {}
        for node_id, line, col in targets:
            try:
                text = await client.hover(uri, line, col)
            except Exception as exc:  # noqa: BLE001
                text = f"<error {type(exc).__name__}>"
            if text:
                hovers[node_id] = text
        out["hover_seconds"] = round(time.time() - t1, 2)
        out["hover_answered"] = len([v for v in hovers.values() if not v.startswith("<error")])
        out["hover_errors"] = len([v for v in hovers.values() if v.startswith("<error")])
        out["hover_samples"] = [v.replace("\n", " ")[:160] for v in list(hovers.values())[:4]]
        out["hover_mean_chars"] = round(sum(map(len, hovers.values())) / max(1, len(hovers)))
        try:
            symbols = await client._send_request("textDocument/documentSymbol", {"textDocument": {"uri": uri}})
            out["document_symbols"] = len(symbols or [])
            out["symbol_samples"] = [f"{s.get('name')}:{s.get('kind')}" for s in (symbols or [])[:5]]
        except Exception as exc:  # noqa: BLE001
            out["document_symbols"] = f"<error {type(exc).__name__}: {str(exc)[:80]}>"
        refs = []
        for node_id, line, col in targets[:6]:
            try:
                found = await client._send_request(
                    "textDocument/references",
                    {"textDocument": {"uri": uri}, "position": {"line": line, "character": col},
                     "context": {"includeDeclaration": False}},
                )
                refs.append(len(found or []))
            except Exception as exc:  # noqa: BLE001
                refs.append(f"<error {type(exc).__name__}>")
        out["reference_counts_first_targets"] = refs
        await client.did_close(uri)
    except Exception as exc:  # noqa: BLE001
        out["failed"] = f"{type(exc).__name__}: {str(exc)[:200]}"
    finally:
        try:
            await client.shutdown()
        except Exception:  # noqa: BLE001
            pass
        shutil.rmtree(work, ignore_errors=True)
    out["total_seconds"] = round(time.time() - t0, 2)
    return out


async def main():
    from intentumdiff.differ import SemanticDiffer
    differ = SemanticDiffer()
    results = []
    for lang in sys.argv[1:]:
        results.append(await measure(lang, differ))
        print(json.dumps(results[-1], indent=1))
    json.dump(results, open("measure.json", "w"), indent=1)


asyncio.run(main())
