import struct,os,sys
rom=open("C:/Users/drifi/Documents/ROM/Pokemon Omega Ruby.3ds",'rb')
def rd(o,n): rom.seek(o); return rom.read(n)
off,size=struct.unpack('<II',rd(0x120,8)); base=off*0x200
n=rd(base,0x200)
rfo,rfs=struct.unpack('<II',n[0x1B0:0x1B8]); rb=base+rfo*0x200
ivfc=rd(rb,0x1000); assert ivfc[:4]==b'IVFC'
mhs=struct.unpack('<I',ivfc[8:12])[0]
# level3 offset: after master hash, aligned 0x1000 ; level3 logical offset from header
l3off,l3size=struct.unpack('<QQ',ivfc[0x3C:0x4C])
hdr_size=0x60+mhs
l3base=rb+((hdr_size+0xFFF)//0x1000)*0x1000
print(hex(l3base),hex(l3size))
h=rd(l3base,0x28); print(h.hex())
hl,dho,dhs,dmo,dms,fho,fhs,fmo,fms,fdo=struct.unpack('<10I',h[:40])
dirmeta=rd(l3base+dmo,dms); filemeta=rd(l3base+fmo,fms)
def name(meta,o,l):
    return meta[o:o+l].decode('utf-16le')
out=sys.argv[1]
files=[]
def walkdir(doff,path):
    parent,sib,child,file,hnext,nl=struct.unpack('<6I',dirmeta[doff:doff+24])
    nm=name(dirmeta,doff+24,nl) if nl else ''
    p=os.path.join(path,nm)
    f=file
    while f!=0xFFFFFFFF:
        fp,fs,fh,fo,fsz,fhn,fnl=struct.unpack('<IIIQQII',filemeta[f:f+40]) if False else (None,)*7
        sib2,=struct.unpack('<I',filemeta[f+4:f+8]); o,=struct.unpack('<Q',filemeta[f+8:f+16]); sz,=struct.unpack('<Q',filemeta[f+16:f+24]); fnl,=struct.unpack('<I',filemeta[f+28:f+32])
        files.append((os.path.join(p,name(filemeta,f+32,fnl)),o,sz)); f=sib2
    c=child
    while c!=0xFFFFFFFF:
        walkdir(c,p); c=struct.unpack('<I',dirmeta[c+4:c+8])[0]
walkdir(0,'')
print(len(files))
import re
for p,o,sz in files:
    if re.search(r'\.(cro|crs)$',p) or '--all' in sys.argv:
        dst=os.path.join(out,p.lstrip('\\/')); os.makedirs(os.path.dirname(dst),exist_ok=True)
        open(dst,'wb').write(rd(l3base+fdo+o,sz))
open(os.path.join(out,'_list.txt'),'w').write('\n'.join(f"{p}\t{sz}" for p,o,sz in files))
