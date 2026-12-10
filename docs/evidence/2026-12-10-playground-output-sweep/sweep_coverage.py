import json,sys,difflib,urllib.request,collections
B='http://127.0.0.1:7234'
def get(p): return json.load(urllib.request.urlopen(B+p,timeout=120))
def post(p,b):
    r=urllib.request.Request(B+p,json.dumps(b).encode(),{'content-type':'application/json'});return json.load(urllib.request.urlopen(r,timeout=300))
langs=[l if isinstance(l,str) else (l.get('id') or l.get('name')) for l in get('/languages')['languages']]
out=[];agg=collections.Counter()
for lang in langs:
    ex=get(f'/example/{lang}');d=post('/diff',{'old':ex['old'],'new':ex['new'],'language':lang})
    ol,nl=ex['old'].splitlines(),ex['new'].splitlines()
    sm=difflib.SequenceMatcher(None,ol,nl)
    old_changed=set();new_changed=set()
    for t,i1,i2,j1,j2 in sm.get_opcodes():
        if t!='equal':
            old_changed.update(i for i in range(i1,i2) if ol[i].strip()); new_changed.update(j for j in range(j1,j2) if nl[j].strip())
    cov_o=set();cov_n=set()
    for c in d['changes']:
        for nd,cov in ((c.get('old_node'),cov_o),(c.get('new_node'),cov_n)):
            if nd and nd.get('position'):
                p=nd['position'];cov.update(range(p['start_line'],p['end_line']+1))
    miss_o=sorted(old_changed-cov_o);miss_n=sorted(new_changed-cov_n)
    types=collections.Counter(c['change_type'] for c in d['changes'])
    agg.update(types)
    if miss_o or miss_n: agg['langs_with_unreported_lines']+=1
    out.append({'lang':lang,'types':dict(types),'style_only':d.get('is_style_only'),'fallback':d.get('is_fallback'),
      'unreported_old':[ol[i].strip()[:70] for i in miss_o][:4],'unreported_new':[nl[j].strip()[:70] for j in miss_n][:4],
      'descs':[c['description'][:90] for c in d['changes']]})
json.dump({'agg':agg,'langs':out},open(sys.argv[1],'w'),indent=1)
print(dict(agg))
for r in out:
    if r['unreported_old'] or r['unreported_new']: print(r['lang'],'| old:',r['unreported_old'][:2],'| new:',r['unreported_new'][:2])
