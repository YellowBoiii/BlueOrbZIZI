import struct,glob,os
def load(path):
    d=open(path,'rb').read()
    if d[0x80:0x84]!=b'CRO0': return None
    u=lambda o: struct.unpack('<I',d[o:o+4])[0]
    def cs(o):
        e=d.index(b'\0',o); return d[o:e].decode('latin1')
    h={k:u(v) for k,v in dict(name=0x84,size=0x90,codeoff=0xB0,codesz=0xB4,dataoff=0xB8,datasz=0xBC,segoff=0xC8,segn=0xCC,exnoff=0xD0,exnn=0xD4,exioff=0xD8,exin=0xDC,exstr=0xE0,exstrsz=0xE4,immod=0xF0,immodn=0xF4,imnoff=0x100,imnn=0x104,imioff=0x108,imin=0x10C,imaoff=0x110,iman=0x114,imstr=0x118,imstrsz=0x11C,intp=0x128,intpn=0x12C,stp=0x130,stpn=0x134,extp=0xF8,extpn=0xFC).items()}
    return d,u,cs,h
def segs(d,u,h):
    out=[]
    for i in range(h['segn']):
        o=h['segoff']+i*12; out.append((u(o),u(o+4),u(o+8)))
    return out
if __name__=='__main__':
    for p in sorted(glob.glob('romfs/*.cro'))+['romfs/static.crs']:
        r=load(p)
        if not r: print(p,'?'); continue
        d,u,cs,h=r
        nm=cs(h['name'])
        ex=[cs(u(h['exnoff']+i*8)) for i in range(h['exnn'])]
        print(os.path.basename(p),nm,'exN',h['exnn'],'imN',h['imnn'],'imI',h['imin'],'imA',h['iman'],'ex:',ex[:3])
