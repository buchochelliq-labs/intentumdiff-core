import json,re,sys,urllib.request
B='http://127.0.0.1:7234'; out=sys.argv[1]
def get(p): return json.load(urllib.request.urlopen(B+p,timeout=120))
def post(p,b):
    r=urllib.request.Request(B+p,json.dumps(b).encode(),{'content-type':'application/json'});return json.load(urllib.request.urlopen(r,timeout=300))
langs=get('/languages')['languages']; langs=[l if isinstance(l,str) else (l.get('id') or l.get('name')) for l in langs]
rows=[];tot={}
def bump(k): tot[k]=tot.get(k,0)+1
for lang in langs:
    try:
        ex=get(f'/example/{lang}')
        if not ex.get('old') or not ex.get('new'): rows.append((lang,'NO EXAMPLE',[]));bump('no_example');continue
        d=post('/diff',{'old':ex['old'],'new':ex['new'],'language':lang})
    except Exception as e: rows.append((lang,f'ERROR {e}',[]));bump('error');continue
    ch=d.get('changes',[]);issues=[]
    for c in ch:
        desc=c.get('description') or '';o=c.get('old_node') or {};n=c.get('new_node') or {}
        flags=[]
        if not (o.get('facts') or n.get('facts')): flags.append('nofacts')
        for nd in (o,n):
            if nd and nd.get('label')==nd.get('node_type'): flags.append('label=type');break
        if re.search(r"[a-z]+_[a-z_]+\(",desc): flags.append('rawtype')
        if c['change_type']=='MODIFICATION' and o and n and o.get('node_type')!=n.get('node_type'): flags.append('typechange')
        for f in flags: bump(f)
        bump('changes')
        if flags: issues.append(f"{c['change_type'][:5]} {desc[:110]} [{','.join(flags)}]")
    # fact flips on same-label entity pairs
    for c in ch:
        o=(c.get('old_node') or {}).get('facts') or {};n=(c.get('new_node') or {}).get('facts') or {}
        flips=[k for k in o if k in n and o[k] is not None and n[k] is not None and o[k]!=n[k] and isinstance(o[k],bool)]
        if flips: issues.append(f"  factflip {c.get('description','')[:60]}: {flips}");bump('factflip')
    nulls=sum(1 for c in ch for nd in (c.get('old_node'),c.get('new_node')) if nd and nd.get('facts') for v in nd['facts'].values() if v is None)
    rows.append((lang,f"{len(ch)} changes, style_only={d.get('is_style_only')}, fallback={d.get('is_fallback')}",issues))
with open(out,'w') as f:
    f.write('TOTALS '+json.dumps(tot)+'\n\n')
    for l,s,iss in rows:
        f.write(f'## {l}: {s}\n'+''.join(f'  {i}\n' for i in iss))
print(json.dumps(tot))
