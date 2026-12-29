import sys,struct; sys.path.insert(0,'.')
from live import *
S='C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/'+sys.argv[1]
s=Snap(S); H=lambda x:'None' if x is None else hex(x)
b,d=[r for r in s.regions if r[0]==0x8000000][0]
hits=[b+i for i in range(0,len(d)-3,4) if struct.unpack_from('<I',d,i)[0]==0x5DF370]
print(len(hits),[hex(h) for h in hits])
gm=s.u32(0x62F7C4); dm=s.u32(gm+0x1C); mmgr=s.u32(dm+0x20)
for h in hits:
    print(hex(h),'id@0xC',H(s.u16(h+0xC)),'obj@0xE',H(s.u16(h+0xE)),'mv@0x10',H(s.u16(h+0x10)),'flags@4',H(s.u32(h+4)),'pos114',[round(s.f32(h+0x114+4*i),1) for i in range(3)])
print('mmgr scan for pointers to hits array base')
if hits:
    base=hits[0]
    for o in range(0,0x4000,4):
        if s.u32(mmgr+o)==base: print('mmgr+%x -> models base'%o)
