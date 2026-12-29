import re
STD={'St':'std','Sa':'std::allocator','Sb':'std::basic_string','Ss':'std::string','Si':'std::istream','So':'std::ostream','Sd':'std::iostream'}
def dem(s):
    try:
        r,i=_name(s,0); return r
    except Exception: return s
def _name(s,i):
    if s[i]=='N':
        i+=1; parts=[]
        while s[i]!='E':
            if s[i] in 'rVK': i+=1; continue
            if s[i]=='I':
                args,i=_targs(s,i); parts[-1]+= '<'+', '.join(args)+'>'; continue
            p,i=_comp(s,i); parts.append(p)
        return '::'.join(parts),i+1
    p,i=_comp(s,i)
    if i<len(s) and s[i]=='I':
        args,i=_targs(s,i); p+='<'+', '.join(args)+'>'
    return p,i
def _comp(s,i):
    if s[i]=='S':
        if s[i+1] in 'taibsd' : return STD[s[i:i+2]],i+2
        j=s.index('_',i); return '?S'+s[i+1:j],j+1
    m=re.match(r'\d+',s[i:])
    n=int(m.group()); i+=len(m.group()); return s[i:i+n],i+n
BUILT={'i':'int','j':'unsigned','c':'char','b':'bool','f':'float','d':'double','s':'short','t':'unsigned short','l':'long','m':'unsigned long','v':'void','a':'signed char','h':'unsigned char','w':'wchar_t','x':'long long','y':'unsigned long long'}
def _targs(s,i):
    i+=1; args=[]
    while s[i]!='E':
        if s[i]=='L':
            j=s.index('E',i); args.append(s[i+1:j]); i=j+1; continue
        if s[i] in 'PRK':
            pre=s[i]; i+=1; a,i=_targ1(s,i); args.append(a+{'P':'*','R':'&','K':' const'}[pre]); continue
        a,i=_targ1(s,i); args.append(a)
    return args,i+1
def _targ1(s,i):
    if s[i] in BUILT: return BUILT[s[i]],i+1
    if s[i] in 'PRK':
        pre=s[i]; a,i2=_targ1(s,i+1); return a+{'P':'*','R':'&','K':' const'}[pre],i2
    return _name(s,i)
if __name__=='__main__':
    for t in ['N5field6mmodel9MoveModelE','N3gfl4base9SingletonIN9xy_system8dress_up14DressUpManagerEEE','N2nn3nex8CallbackIN6gflnet3nex10NexManagerEPNS0_11CallContextEEE']: print(dem(t))
