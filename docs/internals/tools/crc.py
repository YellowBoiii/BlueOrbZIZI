import struct
def crc(d,init=0xFFFF):
    c=init
    for b in d:
        c^=b<<8
        for _ in range(8): c=((c<<1)^0x1021)&0xFFFF if c&0x8000 else (c<<1)&0xFFFF
    return c
def blocks(s):
    out=[];off=0
    for i in range(58):
        e=0x75e14+8*i; ln,id_,cs=struct.unpack('<IHH',s[e:e+8]); out.append((e,off,ln,cs)); off+=(ln+0x1ff)//0x200*0x200
    return out
if __name__=='__main__':
    s=open('../harness/main.sav','rb').read()
    for e,off,ln,cs in blocks(s)[:8]:
        print(hex(off),hex(ln),hex(cs),hex(crc(s[off:off+ln])))
