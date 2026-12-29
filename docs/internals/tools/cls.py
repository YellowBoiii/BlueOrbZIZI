import json,sys
vts=json.load(open('C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_work/vtables.json'))
CB=0x40000000
VT={}
for v in vts:
    if v['mod']=='exe' and v['ott']==0: VT.setdefault(v['vtable'],v['cls'])
def modvt(mod,base):
    for v in vts:
        if v['mod']==mod and v['ott']==0: VT.setdefault(base+v['vtable']-CB,v['cls']+'@'+mod)
def cname(vp): return VT.get(vp)
