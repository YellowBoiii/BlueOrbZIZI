import sys; sys.path.insert(0,'.')
from cro import *
d,u,cs,h=load('romfs/static.crs')
print(h['size'],h['codeoff'],h['codesz'],h['dataoff'],h['datasz'])
sg=segs(d,u,h); print([(hex(a),hex(b),c) for a,b,c in sg])
import re
ex=[]
for i in range(h['exnn']):
    no,so=u(h['exnoff']+i*8),u(h['exnoff']+i*8+4)
    ex.append((cs(no),so))
print(len(ex))
for n,s in ex: 
    if not re.match(r'_ZNSt|_ZNSs|_ZSt|_ZNKSt|_ZNSb|_ZN9__gnu',n): print(n,hex(s))
