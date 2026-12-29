import sys,struct,json
sys.path.insert(0,'.')
from capstone import *
d=open('code.bin','rb').read()
db=None
def sym(a):
    global db
    if db is None:
        db=json.load(open('db.json'))
    for t in (0,1):
        v=db.get('exe:%x'%(a|t))
        if v and v['names']: return v['names'][0][0]
    return None
def dis(addr,n=60,thumb=False):
    md=Cs(CS_ARCH_ARM,CS_MODE_THUMB if thumb else CS_MODE_ARM)
    o=addr-0x100000
    out=[]
    for i in md.disasm(d[o:o+n*4],addr):
        s=''
        if i.mnemonic.startswith('bl') and i.op_str.startswith('#'):
            t=int(i.op_str[1:],16); nm=sym(t); s='   ; '+(nm or '')
        if 'pc' in i.op_str and i.mnemonic.startswith('ldr') and '[pc' in i.op_str:
            m=i.op_str.split('#')[-1].rstrip(']'); 
            try:
                off=int(m,16 if m.startswith('0x') else 10); pa=((i.address+ (4 if thumb else 8))&~3)+off
                s='   ; =0x%08x'%struct.unpack_from('<I',d,pa-0x100000)[0]
            except: pass
        out.append('%08x: %-8s %s%s'%(i.address,i.mnemonic,i.op_str,s))
        if len(out)>=n: break
    return '\n'.join(out)
if __name__=='__main__':
    a=int(sys.argv[1],16); n=int(sys.argv[2]) if len(sys.argv)>2 else 60
    print(dis(a&~1,n,thumb=bool(a&1) or '-t' in sys.argv))
