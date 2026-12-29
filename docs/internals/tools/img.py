"""Build relocated images. Exe: addr = file off + 0x100000. CRO: module-relative addr = file offset (+ extra bss); exe refs absolute."""
import struct,sys
sys.path.insert(0,'.')
from cro import load,segs
EXE=open('code.bin','rb').read()
EXE_BASE=0x100000
EXE_SIZE=0x47A000+0x72000+0x44000
CB=0x40000000
EXE_SEGS=[(0x100000,0x479604),(0x57A000,0x71A14),(0x5EC000,0xc2620)]  # seg0 text, seg1 rodata, seg2 data(+bss)
class Mem:
    def __init__(self,data,base): self.d=bytearray(data); self.base=base
    def u32(self,a):
        o=a-self.base
        if 0<=o<=len(self.d)-4: return struct.unpack_from('<I',self.d,o)[0]
        return None
    def put(self,a,v):
        o=a-self.base
        if 0<=o<=len(self.d)-4: struct.pack_into('<I',self.d,o,v&0xFFFFFFFF)
    def cstr(self,a,n=300):
        o=a-self.base
        if not (0<=o<len(self.d)): return None
        e=self.d.find(b'\0',o,o+n); 
        return bytes(self.d[o:e if e>=0 else o+n])
def exe_mem(): return Mem(EXE[:EXE_SIZE],EXE_BASE)
def cro_mem(path):
    d,u,cs,h=load(path)
    m=Mem(d,CB)
    sg=segs(d,u,h)
    # extend for bss? skip
    def segaddr(tag):
        idx=tag&0xF; off=tag>>4
        return CB+sg[idx][0]+off if idx<len(sg) else None
    # internal patches (12 bytes)
    n=h['intpn']; o=h['intp']
    for i in range(n):
        e=o+i*12
        tag,ty,sidx,_,_2,add=struct.unpack_from('<IBBBBI',d,e)
        loc=segaddr(tag)
        if loc is None: continue
        if ty in (2,3):  # abs / rel
            tgt=CB+sg[sidx][0]+add if sidx<len(sg) else add
            if ty==2: m.put(loc,tgt)
    # anonymous imports -> exe symbols
    sd,su,scs,sh=load('romfs/static.crs')
    ssg=segs(sd,su,sh)
    o=h['imaoff']
    for i in range(h['iman']):
        tag,pofs=struct.unpack_from('<II',d,o+i*8)
        idx=tag&0xF; off=tag>>4
        # exe segments from the static.crs seg table (addr = seg base + off)
        base=ssg[idx][0] if idx<len(ssg) else 0
        target=base+off
        p=pofs
        while True:
            etag,ty,last,_,_,add=struct.unpack_from('<IBBBBI',d,p)
            loc=segaddr(etag)
            if loc is not None and ty==2: m.put(loc,target+add)
            p+=12
            if last: break
    return m,d,u,cs,h,sg
