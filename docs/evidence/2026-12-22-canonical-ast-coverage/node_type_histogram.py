"""Node-type histogram per language over the language-assessment fixtures."""
import collections, glob, inspect, json, sys
from intentumdiff import SemanticDiffer
fixtures, out = sys.argv[1], sys.argv[2]
d = SemanticDiffer()
if '--sig' in sys.argv:
    print(inspect.signature(d.parse)); sys.exit()
hist = collections.defaultdict(collections.Counter); errors = collections.Counter(); sources = collections.Counter()
def walk(node, lang):
    hist[lang][node.node_type] += 1
    for c in node.children: walk(c, lang)
for path in sorted(glob.glob(fixtures + '/*.json')):
    for case in json.load(open(path))['cases']:
        lang = case['language_id']
        for side in ('old', 'new'):
            try:
                tree, _ = d.parse(case[side], case.get('filename') or 'probe', language_hint=lang)
                walk(tree, lang); sources[lang] += 1
            except Exception as e:
                errors[lang] += 1
                if errors[lang] == 1: print(lang, repr(e)[:160], file=sys.stderr)
json.dump({'hist': hist, 'errors': errors, 'sources': sources}, open(out, 'w'))
print(len(hist), 'languages', sum(sources.values()), 'sources', sum(errors.values()), 'errors')
