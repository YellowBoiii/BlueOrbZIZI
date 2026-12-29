import sys,json,re,struct,bisect
sys.path.insert(0,'.')
from capstone import *
d=open('code.bin','rb').read()
fl=json.load(open('funclist.json'))
ex=sorted(set(a for m,a in fl if m=='exe'))
def decode_func(a,end):
    thumb=a&1; start=a&~1
    md=Cs(CS_ARCH_ARM,CS_MODE_THUMB if thumb else CS_MODE_ARM); md.detail=False
    return list(md.disasm(d[start-0x100000:end-0x100000],start))
if __name__=='__main__':
    pat=re.compile(sys.argv[1]); mn=int(sys.argv[2]) if len(sys.argv)>2 else 1
    pat2=re.compile(sys.argv[3]) if len(sys.argv)>3 else None
    res=[]
    for i,a in enumerate(ex):
        end=ex[i+1] if i+1<len(ex) else 0x579604
        end=min(end,(a&~1)+0x800)
        ins=decode_func(a,end)
        txt='\n'.join(f'{x.mnemonic} {x.op_str}' for x in ins)
        if len(pat.findall(txt))>=mn and (pat2 is None or pat2.search(txt)): res.append(a)
    print(len(res)); print(' '.join(hex(r) for r in res[:80]))
