import sys,struct
sys.path.insert(0,'.')
from live import *
S='C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/'+sys.argv[1]
s=Snap(S)
tg=[int(x,16) for x in sys.argv[2:]]
for b,d in s.regions:
    if b==0x6F3000: continue
    for i in range(0,len(d)-3,4):
        v=struct.unpack_from('<I',d,i)[0]
        for t in tg:
            if t<=v<t+0x10 and (v-t)==0: print(hex(b+i),'->',hex(v))
