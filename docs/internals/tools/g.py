import socket,struct,os,re
T='C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/tmp.bin'
_s=socket.create_connection(("127.0.0.1",7131),timeout=600); _f=_s.makefile("rw")
def c(x): _f.write(x+"\n"); _f.flush(); return _f.readline().strip()
def rd(a,n):
    c(f"dump {a:X} {n:X} {T}"); return open(T,'rb').read()
def u32(a): return struct.unpack('<I',rd(a,4))[0]
def u16(a): return struct.unpack('<H',rd(a,2))[0]
def wr(a,b): return c(f"wr {a:X} {b.hex()}")
def pos():
    m=re.search(r"Z:(\d+) P:\(([-\d]+),([-\d]+),([-\d]+)\)",c("status")); return tuple(int(x) for x in m.groups()) if m else None
def mm(): return u32(u32(0x62F7C4)+0x48)
def warp(z):
    m=mm(); print('MM',hex(m),'F8',hex(u32(m+0xF8))); wr(m+0xF8,struct.pack('<II',z,0))
