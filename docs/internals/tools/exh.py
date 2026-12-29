import struct
rom=open("C:/Users/drifi/Documents/ROM/Pokemon Omega Ruby.3ds",'rb')
rom.seek(0x120); off,size=struct.unpack('<II',rom.read(8)); base=off*0x200
rom.seek(base+0x200); e=rom.read(0x400)
for i,n in enumerate(['text','ro','data']):
    a,p,s=struct.unpack('<III',e[0x10+i*12:0x1C+i*12]); print(n,hex(a),hex(p),hex(s))
print('bss',hex(struct.unpack('<I',e[0x3C:0x40])[0]))
