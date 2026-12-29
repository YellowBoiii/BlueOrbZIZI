import sys,struct
z=int(sys.argv[1]); x=float(sys.argv[2]); zz=float(sys.argv[3])
s=bytearray(open('../harness/main.sav','rb').read())
for o in (0x1402,): s[o:o+2]=struct.pack('<H',z)
for o in (0x1410,0x1504): s[o:o+4]=struct.pack('<f',x); s[o+8:o+12]=struct.pack('<f',zz)
open('d/user/savedata/000400000011C400/main','wb').write(s)
from crc import crc,blocks
for e,off,ln,cs in blocks(s):
    s[e+6:e+8]=struct.pack('<H',crc(bytes(s[off:off+ln])))
open('d/user/savedata/000400000011C400/main','wb').write(s)
