import sys; sys.path.insert(0,'.')
from live import *
S='C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/'+sys.argv[1]
s=Snap(S); H=lambda x:'None' if x is None else hex(x)
gm=s.u32(0x62F7C4); dm=s.u32(gm+0x1C); mm=s.u32(gm+0x48); em=s.u32(gm+0x18)
print('GM',hex(gm),'DM',hex(dm),'MM',hex(mm),'EM',hex(em))
team=s.u32(dm+0x14); print('team',hex(team),'count',s.u8(team+0x18))
for i in range(7): print(' slot',i,H(s.u32(team+4*i)))
print('zone dm+0x124',s.u16(dm+0x124),'mm+0xF0',s.u32(mm+0xF0),'mm+0xF8',H(s.u32(mm+0xF8)),'mm+0xFC',H(s.u32(mm+0xFC)))
print('dm+0x20 modelmgr',H(s.u32(dm+0x20)))
print('em',[H(s.u32(em+o)) for o in (0,4,8,0xC)])
print('MPROC',[H(s.u32(0x8C69214+o)) for o in range(0,0x60,4)])
