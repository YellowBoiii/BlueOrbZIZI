import sys,struct; sys.path.insert(0,'.')
from live import *
S='C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/'+sys.argv[1]
s=Snap(S)
bases=[0x8d1e9a8,0x8d1f458,0x8d1ff08,0x8d209b8]
if len(sys.argv)>2: bases=[int(x,16) for x in sys.argv[2:]]
def w(a):
    v=s.u32(a); return v
print('off   '+'  '.join('%10s'%('slot%d'%i) for i in range(len(bases))))
for off in range(0,0x400,4):
    vs=[w(b+off) for b in bases]
    if all(v==0 for v in vs): continue
    f=lambda v: ('%08x'%v)
    print('%04x  '%off+'  '.join(f(v) for v in vs), ' '.join('%8.2f'%struct.unpack('<f',struct.pack('<I',v))[0] if 0x30000000<v<0x50000000 or 0x80000000<v<0xc0000000 or (0x3a000000<v<0x45000000) else '' for v in vs[:1]))
