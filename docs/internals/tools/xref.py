import sys,struct,bisect,json,glob,os
sys.path.insert(0,'.')
from img import *
_fl=json.load(open('funclist.json'))
starts={}
for m,a in _fl: starts.setdefault(m,[]).append(a&~1)
for m in starts: starts[m]=sorted(set(starts[m]))
_exe=exe_mem()
_db=None
def name(mod,a):
    global _db
    if _db is None: _db=json.load(open('db.json'))
    for t in (0,1):
        v=_db.get(f'{mod}:{(a|t):x}')
        if v and v['names']: return v['names'][0][0]
def func_at(mod,loc):
    s=starts[mod]; i=bisect.bisect_right(s,loc)-1
    return s[i] if i>=0 else None
def xrefs_exe(val):
    res=[]
    for o in range(0,0x479604-3,4):
        if struct.unpack_from('<I',_exe.d,o)[0]==val:
            f=func_at('exe',o+0x100000); res.append((o+0x100000,f))
    return res
def xrefs_data(val,lo=0x57A000,hi=0x630000):
    return [a for a in range(lo,hi,4) if _exe.u32(a)==val]
if __name__=='__main__':
    v=int(sys.argv[1],16)
    r=xrefs_exe(v)
    fs=sorted(set(f for _,f in r if f))
    print(len(r),'refs in',len(fs),'functions')
    for f in fs[:60]: print(hex(f),name('exe',f) or '')
