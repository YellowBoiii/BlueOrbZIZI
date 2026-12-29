import sys,re,struct,json,glob,os
sys.path.insert(0,'.')
from img import *
from dem import dem
exe=exe_mem()
# cxxabi vptrs
SI=6112368; CL=6112352; VMI=6112384
def scan(mem,lo,hi,tag):
    tis={}
    for a in range(lo,hi-8,4):
        v=mem.u32(a)
        if v not in (SI,CL,VMI): continue
        np_=mem.u32(a+4)
        s=mem.cstr(np_,200) if np_ else None
        if not s or len(s)<2: continue
        try: st=s.decode()
        except: continue
        if not re.fullmatch(r'(?:N[A-Za-z0-9_]+E|[0-9]+[A-Za-z_][A-Za-z0-9_]*)',st): continue
        bases=[]
        if v==SI: bases=[mem.u32(a+8)]
        elif v==VMI:
            cnt=mem.u32(a+12)
            if cnt and cnt<16:
                for i in range(cnt): bases.append(mem.u32(a+16+i*8))
        tis[a]=dict(mangled=st,name=dem(st),kind={SI:'si',CL:'none',VMI:'vmi'}[v],bases=bases,mod=tag)
    return tis
allti={}
allti.update(scan(exe,0x57A000,0x100000+EXE_SIZE,'exe'))
print('exe',len(allti))
mods={}
for p in sorted(glob.glob('romfs/*.cro')):
    m,d,u,cs,h,sg=cro_mem(p)
    tag=os.path.basename(p)[:-4]
    ti=scan(m,CB+sg[1][0],CB+sg[2][0]+sg[2][1],tag)
    mods[tag]=(m,h,sg,ti)
    allti.update(ti)
    if ti: print(tag,len(ti))
json.dump({hex(k):v for k,v in allti.items()},open('typeinfo.json','w'),indent=0)
print(len(allti))
