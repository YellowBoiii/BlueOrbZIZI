import struct,re,json
d=open('code.bin','rb').read()
BASE=0x100000
TEXT_END=0x100000+0x479604
u32=lambda o: struct.unpack_from('<I',d,o)[0]
size=0x47A000+0x72000+0x44000
def rd(a): 
    o=a-BASE
    return u32(o) if 0<=o<size-3 else None
# type name strings: start with N or digit, mangled
names={}
for m in re.finditer(rb'\x00((?:N|[0-9]|P|S)[A-Za-z0-9_]{3,}E?)\x00',d[0x47A000:0x47A000+0x72000+0x44000]):
    pass
# find all words pointing to a string that looks like a typename: scan ro+data for typeinfo structs
ro_lo=0x57A000-BASE; hi=size
cands={}
for o in range(ro_lo,hi-12,4):
    vptr,nameptr=u32(o),u32(o+4)
    if not (BASE<=nameptr<BASE+size): continue
    no=nameptr-BASE
    s=d[no:no+200].split(b'\0')[0]
    if len(s)<2 or not re.fullmatch(rb'(?:N[A-Za-z0-9_]+E|[0-9]+[A-Za-z_][A-Za-z0-9_]*|S[a-z])',s): continue
    # vptr must point into ro/data
    if not (BASE<=vptr<BASE+size): continue
    cands[o+BASE]=(vptr,s.decode(),nameptr)
print(len(cands))
# classify by vptr value histogram
import collections
h=collections.Counter(v[0] for v in cands.values()); print(h.most_common(6))
json.dump({hex(k):v for k,v in cands.items()},open('ti_exe.json','w'))
