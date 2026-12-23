import json,urllib.request,collections,re,sys
B='http://127.0.0.1:7235'
langs=json.load(urllib.request.urlopen(B+'/languages'))
langs=[l['id'] if isinstance(l,dict) else l for l in (langs.get('languages',langs) if isinstance(langs,dict) else langs)]
tot=nof=kind=onlykind=raw=rawk=prevnof=0; errs=[]; kc=collections.Counter(); perl=collections.defaultdict(lambda:[0,0]); unk=collections.Counter(); rows=[]
for lang in langs:
    try:
        ex=json.load(urllib.request.urlopen(B+'/example/'+lang))
        r=urllib.request.Request(B+'/diff',json.dumps({'old':ex['old'],'new':ex['new'],'language':lang}).encode(),{'content-type':'application/json'})
        d=json.load(urllib.request.urlopen(r,timeout=300))
    except Exception as e: errs.append((lang,str(e)[:80])); continue
    for c in d['changes']:
        tot+=1; f={}
        for side in ('old_node','new_node'):
            fa=((c.get(side) or {}).get('facts') or {})
            f.update({a:v for a,v in fa.items() if v not in (None,False,0)})
        k=f.get('construct_kind'); other={a for a in f if a!='construct_kind'}
        perl[lang][1]+=1
        if not f: nof+=1
        if not other: prevnof+=1
        if k: kind+=1; kc[k]+=1; perl[lang][0]+=1
        if k and not other: onlykind+=1
        israw=bool(re.search(r"[a-z]+_[a-z_]+\(",c.get('description','')))
        raw+=israw; rawk+= (israw and bool(k))
        n=c.get('new_node') or c.get('old_node')
        if not k: unk[(lang,n['node_type'])]+=1
        rows.append((lang,c['change_type'],n['node_type'],k,sorted(other),c.get('description','')[:100]))
print('errors',errs)
print('changes',tot,'| no facts now',nof,'| no facts before (ignoring kind)',prevnof,'| with construct_kind',kind,'| kind is the only fact',onlykind,'| rawtype desc',raw,'of which have kind',rawk)
print(kc.most_common())
print('langs with zero kinds:',sorted(l for l,(a,b) in perl.items() if a==0 and b))
print('top unnamed:',unk.most_common(30))
json.dump({'rows':rows,'perl':perl,'kinds':kc,'tot':tot,'nof':nof,'prevnof':prevnof,'kind':kind},open('kind_rows.json','w'))
