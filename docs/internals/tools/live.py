import struct,sys
class Snap:
    def __init__(s,dirn):
        s.regions=[]
        for fn,base in [('data.bin',0x5EC000),('bss.bin',0x630000),('heap.bin',0x8000000),('dllfield.bin',0x6F3000),('static.bin',0x1307000)]:
            try: s.regions.append((base,open(f'{dirn}/{fn}','rb').read()))
            except: pass
    def find(s,a):
        for b,d in s.regions:
            if b<=a<b+len(d): return b,d
    def u32(s,a):
        r=s.find(a)
        if not r or a+4>r[0]+len(r[1]): return None
        return struct.unpack_from('<I',r[1],a-r[0])[0]
    def u16(s,a):
        r=s.find(a); return struct.unpack_from('<H',r[1],a-r[0])[0] if r else None
    def u8(s,a):
        r=s.find(a); return r[1][a-r[0]] if r else None
    def f32(s,a):
        r=s.find(a); return struct.unpack_from('<f',r[1],a-r[0])[0] if r else None
    def bytes(s,a,n):
        r=s.find(a); return r[1][a-r[0]:a-r[0]+n] if r else None
