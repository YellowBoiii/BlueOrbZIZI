import json,csv,sys
ti=json.load(open('typeinfo.json')); ti={int(k,16):v for k,v in ti.items()}
vts=json.load(open('vtables.json'))
CB=0x40000000
def loc(mod,a): return a-CB if a>=CB else a
vt={}
for v in vts:
    if v['ott']==0: vt.setdefault((v['mod'],v['cls']),v)
rows=[]
for a,t in ti.items():
    mod=t['mod']; 
    bases=';'.join(ti[b]['name'] for b in t['bases'] if b in ti)
    v=vt.get((mod,t['name']))
    rows.append((t['name'],mod,'0x%X'%loc(mod,a),'0x%X'%loc(mod,v['vtable']) if v else '',v['n'] if v else '',bases,t['mangled']))
rows.sort()
with open(sys.argv[1],'w',newline='',encoding='utf-8') as f:
    w=csv.writer(f); w.writerow(['class','module','typeinfo_addr_or_offset','vtable_addr_or_offset','n_vslots','bases','mangled']); w.writerows(rows)
print(len(rows))
