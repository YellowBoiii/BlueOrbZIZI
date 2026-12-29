# guest code of the PvP link (ARM), position: block+0x100, block 64 KiB aligned
import sys; sys.path.insert(0,'ks')
from keystone import *
SRC='''
start_battle:            // r0 = args block: gm, netgame, idx, commmode, sit
  push {r4-r9, lr}
  sub sp, sp, #0x14
  mov r4, r0
  ldr r5, [r4]           // gm
  ldr r6, [r5, #0x18]    // em
  mov r0, #8
  ldr ip, =0x12bb5c
  blx ip
  mov r9, r0             // heap 8
  mov r1, r9
  mov r0, #0x290
  ldr ip, =0x123480
  blx ip
  cmp r0, #0
  beq sb_fail
  mov r1, r9
  ldr ip, =0x3db524
  blx ip
  mov r7, r0             // event
  add r8, r7, #0x30      // setup
  ldr r0, [r4, #4]
  str r0, [sp]
  ldr r0, [r4, #0xc]
  str r0, [sp, #4]
  ldr r0, [r4, #8]
  str r0, [sp, #8]
  str r9, [sp, #0xc]
  mov r3, #0             // rule: single
  ldr r2, [r4, #0x10]    // field situation
  mov r1, r5
  mov r0, r8
  ldr ip, =0x1d6af4
  blx ip
  str r8, [r7, #0x20]
  mov r0, #1
  strb r0, [r7, #0x28]
  strb r0, [r7, #0x2b]   // never a whiteout
  ldr r0, [r8, #0xa8]
  orr r0, r0, #0x10000
  str r0, [r8, #0xa8]
  add r0, r8, #0x100
  mov r1, #6
  strb r1, [r0, #0x1c]   // result: none yet
  mov r5, #0
sb_heal:
  ldr r0, [r8, #0x4c]
  ldrb r1, [r0, #0x18]
  cmp r5, r1
  bhs sb_call
  mov r1, r5
  ldr ip, =0x3b6150
  blx ip
  ldr ip, =0x139c00
  blx ip
  add r5, r5, #1
  b sb_heal
sb_call:
  mov r1, r7
  mov r0, r6
  ldr ip, =0x108cb0
  blx ip
  mov r0, r7
sb_fail:
  add sp, sp, #0x14
  pop {r4-r9, pc}
  .ltorg
send_all:                // game, buf, size, cmd
  mov ip, #0xff
  b send_common
send_to:                 // game, buf, size, cmd, [sp] = mask
  ldr ip, [sp]
send_common:
  push {r4-r8, lr}
  mov r4, pc
  lsr r4, r4, #12
  lsl r4, r4, #12
  ldr r5, =0xc00         // tx slot 0
  add r5, r4, r5
  ldr r6, [r5]
  cmp r6, #0
  beq snd_have
  ldr r6, =0x1810
  add r5, r5, r6
  ldr r6, [r5]
  cmp r6, #0
  bne snd_no
snd_have:
  ldr r6, =0x1800
  cmp r2, r6
  bhi snd_big
  strh r2, [r5, #8]
  strb r3, [r5, #10]
  strb ip, [r5, #11]
  ldr r6, [r4, #0x20]
  add r6, r6, #1
  str r6, [r4, #0x20]
  str r6, [r5, #4]       // sequence
  add r7, r5, #0x10
snd_copy:
  subs r2, r2, #1
  ldrbpl r8, [r1], #1
  strbpl r8, [r7], #1
  bpl snd_copy
  mov r6, #1
  str r6, [r5]
  mov r0, #1
  pop {r4-r8, pc}
snd_big:
  ldr r6, [r4, #0x24]
  add r6, r6, #1
  str r6, [r4, #0x24]
snd_no:
  mov r0, #0
  pop {r4-r8, pc}
recv_any:                // game, &sender, buf, len, [sp] = &cmd, [sp+4] = &size
  push {r0-r8, sb, sl, fp, lr}
  mvn sl, #0
  b recv_common
recv_cmd:                // game, &sender, buf, len, [sp] = cmd, [sp+4] = &size
  push {r0-r8, sb, sl, fp, lr}
  ldrb sl, [sp, #0x34]
recv_common:
  mov r4, pc
  lsr r4, r4, #12
  lsl r4, r4, #12
  ldr r5, =0x3c20        // rx slot 0
  add r5, r4, r5
  mov r6, #0             // best slot
  mvn r7, #0             // best sequence
  mov r8, #5
rc_scan:
  ldr r0, [r5]
  cmp r0, #1
  bne rc_next
  ldrb r0, [r5, #10]
  cmn sl, #1
  beq rc_ok
  cmp r0, sl
  bne rc_next
rc_ok:
  ldr r0, [r5, #4]
  cmp r0, r7
  bhs rc_next
  mov r7, r0
  mov r6, r5
rc_next:
  ldr r0, =0x1810
  add r5, r5, r0
  subs r8, r8, #1
  bne rc_scan
  cmp r6, #0
  beq rc_none
  ldr r0, [sp, #4]
  ldrb r1, [r6, #11]
  str r1, [r0]
  ldrb r2, [r6, #10]
  cmn sl, #1
  bne rc_size
  ldr r0, [sp, #0x34]
  cmp r0, #0
  strbne r2, [r0]
rc_size:
  ldrh r3, [r6, #8]
  ldr r0, [sp, #0x38]
  cmp r0, #0
  strhne r3, [r0]
  ldr r1, [sp, #0xc]
  cmp r3, r1
  movhi r3, r1
  ldr r1, [sp, #8]
  add r2, r6, #0x10
rc_copy:
  subs r3, r3, #1
  ldrbpl r0, [r2], #1
  strbpl r0, [r1], #1
  bpl rc_copy
  mov r0, #0
  str r0, [r6]
  mov r0, #1
  add sp, sp, #0x10
  pop {r4-r8, sb, sl, fp, pc}
rc_none:
  mov r0, #0
  add sp, sp, #0x10
  pop {r4-r8, sb, sl, fp, pc}
sync_start:              // game, id
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  str r1, [ip, #4]
  ldr r1, [ip, #8]
  add r1, r1, #1
  str r1, [ip, #8]
  mov r0, #0
  bx lr
sync_done:               // game, id
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  ldr r0, [ip, #8]
  ldr r1, [ip, #0xc]
  cmp r1, r0
  movhs r0, #1
  movlo r0, #0
  bx lr
linked:
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  ldr r0, [ip, #0x10]
  bx lr
net_error:
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  ldr r0, [ip, #0x14]
  bx lr
my_index:
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  ldr r0, [ip, #0x18]
  bx lr
is_host:
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  ldr r0, [ip, #0x18]
  rsbs r0, r0, #1
  movmi r0, #0
  bx lr
two:
  mov r0, #2
  bx lr
zero:
  mov r0, #0
  bx lr
the_end:
'''
names=['start_battle','send_all','send_to','recv_any','recv_cmd','sync_start','sync_done','linked','net_error','my_index','is_host','two','zero','the_end']
import re
src=re.sub(r'//.*','',SRC)
# keystone has no .ltorg pools at will: turn "ldr rX, =imm" into movw-free pairs through an explicit pool
pool={}
def lit(m):
    v=int(m.group(2),16); pool.setdefault(v,'lit_%x'%v); return 'ldr %s, %s'%(m.group(1),pool[v])
def expand(s):
    out=[];
    for part in s.split('.ltorg'):
        pool.clear(); p=re.sub(r'ldr (\w+), =(0x[0-9a-f]+)',lit,part)
        i=len(out)
        for v,l in list(pool.items()):
            p=re.sub(r'\b%s\b'%l,'%s_%d'%(l,i),p)
        p+='\n'+'\n'.join('%s_%d: .word 0x%x'%(l,i,v) for v,l in pool.items())
        out.append(p)
    return '\n'.join(out)
s=expand(src.replace('the_end:',''))
ks=Ks(KS_ARCH_ARM,KS_MODE_ARM)
def asm(t): 
    b,_=ks.asm(t,0x100); return bytes(b)
code=asm(s)
# label offsets: append a table of words
t=s+'\n'+'\n'.join('.word %s'%n for n in names if n!='the_end')
full=asm(t); import struct
offs=struct.unpack('<%dI'%(len(names)-1),full[len(code):len(code)+4*(len(names)-1)])
w=struct.unpack('<%dI'%(len(code)//4),code)
print(len(code),{n:hex(o) for n,o in zip(names,offs)})
with open('blob.rs','w') as f:
    f.write('const GUEST_CODE: [u32; %d] = [\n'%len(w))
    for i in range(0,len(w),8): f.write('    '+', '.join('0x%04X_%04X'%(x>>16,x&0xffff) for x in w[i:i+8])+',\n')
    f.write('];\n')
    for n,o in zip(names,offs): f.write('const G_%s: u32 = 0x%X;\n'%(n.upper(),o))
open('blob.bin','wb').write(bytes(0x100)+code)
