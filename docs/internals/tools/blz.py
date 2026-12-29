import struct,sys
d=open('.code.raw','rb').read()
tb,extra=struct.unpack('<II',d[-8:])
hdr=tb>>24; bottom=tb&0xFFFFFF
print(hex(tb),hex(extra),len(d))
comp=bytearray(d); out=bytearray(d)+bytearray(extra)
# decode backwards
src=len(d)-hdr; dst=len(out)
lo=len(d)-bottom
while src>lo:
    src-=1; flags=out[src]
    for i in range(8):
        if src<=lo: break
        if flags&0x80:
            src-=2; v=out[src]|(out[src+1]<<8)
            ln=(v>>12)+3; disp=(v&0xFFF)+3
            for _ in range(ln):
                dst-=1; out[dst]=out[dst+disp]
        else:
            src-=1; dst-=1; out[dst]=out[src]
        flags=(flags<<1)&0xFF
    
open('code.bin','wb').write(out[:len(d)+extra])
print(len(out), dst)
