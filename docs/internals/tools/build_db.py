import sys,re,json,glob,os,struct,collections
sys.path.insert(0,'.')
from img import *
from cro import load,segs
from dem import dem
C='C:/Users/drifi/Documents/BlueOrb/dist/BlueOrb/BlueOrb/cache/3dsrecomp/000400000011C400/'
# module order
mods=re.findall(r'\{"(\w+)", &m(\d+)_base',open(C+'entries.c',encoding='latin1').read()[-200000:] if False else '')
txt=open(C+'entries.c',encoding='latin1').read()
i=txt.index('recomp_modules[]'); mods=re.findall(r'\{"(\w+)", &m(\d+)_base',txt[i:i+20000])
modname={int(n):nm for nm,n in mods}
print(len(modname))
funcs={}  # (mod, addr)-> dict
def addf(mod,addr,**kw):
    k=(mod,addr); e=funcs.setdefault(k,dict(mod=mod,addr=addr,name=None,conf=None,src=None,cls=None))
    for a,b in kw.items():
        if b is not None and (e.get(a) is None): e[a]=b
    return e
for m in re.finditer(r'^uint32_t ([ft])_([0-9A-F]{8})\(',open(C+'functions.h').read(),re.M):
    addf('exe',int(m.group(2),16)|(1 if m.group(1)=='t' else 0))
for n,nm in modname.items():
    p=C+f'm{n:03d}_functions.h'
    for m in re.finditer(r'^uint32_t m\d+_([ft])_([0-9A-F]{8})\(',open(p).read(),re.M):
        addf(nm,int(m.group(2),16)|(1 if m.group(1)=='t' else 0))
print(len(funcs))
json.dump([[k[0],k[1]] for k in funcs],open('funclist.json','w'))
