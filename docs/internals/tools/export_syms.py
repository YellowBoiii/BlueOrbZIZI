import json,csv,sys,os
db=json.load(open('db.json'))
out=sys.argv[1]; os.makedirs(out,exist_ok=True)
rank=lambda n:(0 if n[2].startswith('static.crs') else 1 if '~' in n[0] else 2 if '[ctor?]' in n[0] else 3 if '::vfn_' in n[0] else 4 if n[0].startswith('ref:') else 5)
rows=[]
for k,v in db.items():
    mod,a=k.split(':'); a=int(a,16)
    if not v['names']:
        continue
    ns=sorted(v['names'],key=rank)
    best=ns[0]
    vf=[n for n in ns if '::vfn_' in n[0] or '::~' in n[0]]
    classes=set(n[0].split('::vfn_')[0].split('::~')[0] for n in vf)
    if len(classes)>=3 and best in vf:
        best=('shared_virtual_stub[%d classes, e.g. %s]'%(len(classes),sorted(classes)[0]),'INFERRED','same function address in vtables of %d unrelated classes (nullsub/getter/default impl)'%len(classes))
    alias=';'.join(sorted(set(n[0] for n in ns[1:]))[:6])
    rows.append((mod,'0x%08X'%(a&~1),'thumb' if a&1 else 'arm',best[0],best[1],alias,best[2][:160]))
rows.sort(key=lambda r:(r[0]!='exe',r[0],r[1]))
with open(out+'/symbols_named.csv','w',newline='',encoding='utf-8') as f:
    w=csv.writer(f); w.writerow(['module','addr_or_module_offset','isa','name','confidence','aliases','evidence']); w.writerows(rows)
# all functions list (including unnamed) for exe only: boundaries from the recompiler
allf=[(k.split(':')[0],int(k.split(':')[1],16)) for k in db]
with open(out+'/function_starts.csv','w') as f:
    f.write('module,addr_or_module_offset,isa\n')
    for m,a in sorted(allf,key=lambda x:(x[0]!='exe',x[0],x[1]&~1)): f.write('%s,0x%08X,%s\n'%(m,a&~1,'thumb' if a&1 else 'arm'))
print(len(rows),len(allf))
