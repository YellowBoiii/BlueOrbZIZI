import struct,sys
rom=open(sys.argv[1],'rb')
def rd(o,n): rom.seek(o); return rom.read(n)
h=rd(0,0x200); assert h[0x100:0x104]==b'NCSD'
off,size=struct.unpack('<II',h[0x120:0x128]); base=off*0x200
n=rd(base,0x200); assert n[0x100:0x104]==b'NCCH'
print('titleid',n[0x108:0x110][::-1].hex(), 'flags',n[0x188:0x190].hex())
exo,exs=struct.unpack('<II',n[0x1A0:0x1A8]); 
ex=rd(base+exo*0x200,0x200)
files=[]
for i in range(10):
    nm=ex[i*16:i*16+8].rstrip(b'\0'); o,s=struct.unpack('<II',ex[i*16+8:i*16+16])
    if nm: files.append((nm,o,s))
print(files)
exh=rd(base+0x200,0x200) # exheader
print('exheader flag',exh[0xD]&1, 'name',exh[:8])
for nm,o,s in files:
    d=rd(base+exo*0x200+0x200+o,s)
    open(nm.decode()+'.raw','wb').write(d)
