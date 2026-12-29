# guest code of the link trade (ARM), position: block+0x100, first 4 KiB page of the block. Same method as pvp_blob.py.
# usage: py -I trade_blob.py  -> trade_blob.rs (needs keystone, in ./ks or installed)
import sys,re,struct; sys.path.insert(0,'ks')
from keystone import *
SRC='''
start_trade:             // r0 = args: gm, fake session, index, trainer card of the friend (0x170 bytes)
  push {r4-r8, lr}
  mov r4, r0
  ldr r5, [r4]           // gm
  ldr r6, [r5, #0x18]    // em
  mov r0, r6
  ldr ip, =0x12bb54      // heap of the EventManager
  blx ip
  mov r8, r0
  mov r1, r0
  mov r0, #0xad0
  ldr ip, =0x123480
  blx ip
  cmp r0, #0
  beq st_end
  mov r1, r8
  ldr ip, =0x3e489c      // EventPssProclink
  blx ip
  mov r7, r0
  mov r1, r8
  mov r0, #0x180
  ldr ip, =0x123480
  blx ip
  cmp r0, #0
  beq st_end
  ldr ip, =0x465098      // MyStatus
  blx ip
  ldr r1, [r4, #8]
  eor r1, r1, #1
  add r1, r7, r1, lsl #2
  add r1, r1, #0xa00
  str r0, [r1, #0x3c]    // trainer of the friend
  ldr r1, [r4, #0xc]
  ldr ip, =0x464924      // MyStatus <- packet
  blx ip
  mov r0, pc
  lsr r0, r0, #12
  lsl r0, r0, #12
  add r0, r0, #0xc0      // private vtable
  str r0, [r7]
  mov r0, #1
  strb r0, [r7, #0x21]   // sub-state 1: the trade list
  strb r0, [r7, #0x31]   // the event does not test the console network
  ldr r0, [r4, #4]
  str r0, [r7, #0x134]
  mov r1, r7
  mov r0, r6
  ldr ip, =0x108cb0
  blx ip
  mov r0, r7
st_end:
  pop {r4-r8, pc}
  .ltorg
update:                  // event, gm : steps of the native event that need the console network are skipped
  mov ip, #1
  strb ip, [r0, #0x31]
  ldr r2, [r0, #0x2c]
  cmp r2, #4
  blo up_go
  cmp r2, #0x18
  bhs up_tail
  mov r2, #0x18
  mov r3, #1
  strb r3, [r0, #0x21]
  str r2, [r0, #0x2c]
  push {r0, r1, r2, lr}
  ldr r1, [r1, #0x1c]
  ldr ip, =0x3e0e24      // arguments of the trade list (end of step 0x17)
  blx ip
  pop {r0, r1, r2, lr}
up_tail:
  mov ip, #0
  strb ip, [r0, #0x99]   // no internet validation of the Pokemon
  ldrb r3, [r0, #0x21]
  cmp r2, #0x18
  bne up_after
  cmp r3, #1             // trade list, trade demo, evolution: anything else means the end
  beq up_go
  cmp r3, #4
  beq up_go
  cmp r3, #5
  beq up_go
  b up_close
up_after:
  cmp r2, #0x1b
  blo up_go
  cmp r2, #0x2f
  bhs up_go
up_close:
  mov r2, #3             // back to the field
  str r2, [r0, #0x2c]
up_go:
  ldr ip, =0x3e27d0
  bx ip
  .ltorg
game_ctor:               // mem, params, .. : NetGame replaced by an object with only a destructor
  mov ip, pc
  lsr ip, ip, #12
  lsl ip, ip, #12
  add ip, ip, #0xf0
  str ip, [r0]
  bx lr
game_free:
  ldr ip, =0x2ff8c0
  bx ip
nothing:
  bx lr
  .ltorg
send_all:                // game, buf, size, cmd
  push {r4-r8, lr}
  mov r4, pc
  lsr r4, r4, #12
  lsl r4, r4, #12
  ldr r5, =0x800         // tx slot 0
  add r5, r4, r5
  mov r8, #4
snd_scan:
  ldr r6, [r5]
  cmp r6, #0
  beq snd_have
  ldr r6, =0x410
  add r5, r5, r6
  subs r8, r8, #1
  bne snd_scan
  b snd_no
snd_have:
  cmp r2, #0x400
  bhi snd_big
  strh r2, [r5, #8]
  strb r3, [r5, #10]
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
  push {r0-r8, lr}
  mov r4, pc
  lsr r4, r4, #12
  lsl r4, r4, #12
  ldr r5, =0x1840        // rx slot 0
  add r5, r4, r5
  mov r6, #0             // best slot
  mvn r7, #0             // best sequence
  mov r8, #8
rc_scan:
  ldr r0, [r5]
  cmp r0, #1
  bne rc_next
  ldr r0, [r5, #4]
  cmp r0, r7
  bhs rc_next
  mov r7, r0
  mov r6, r5
rc_next:
  ldr r0, =0x410
  add r5, r5, r0
  subs r8, r8, #1
  bne rc_scan
  cmp r6, #0
  beq rc_none
  ldr r0, [sp, #4]
  ldrb r1, [r6, #11]
  str r1, [r0]
  ldrb r2, [r6, #10]
  ldr r0, [sp, #0x28]
  cmp r0, #0
  strbne r2, [r0]
  ldrh r3, [r6, #8]
  ldr r0, [sp, #0x2c]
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
  pop {r4-r8, pc}
rc_none:
  mov r0, #0
  add sp, sp, #0x10
  pop {r4-r8, pc}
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
zero:
  mov r0, #0
  bx lr
save_poll:               // synchronised save: { DM, game, ids.., heap at +0x14 }. state at block+0x1c, order of the host at +0x28
  push {r3-r7, lr}
  mov r4, pc
  lsr r4, r4, #12
  lsl r4, r4, #12
  mov r5, r0
  ldr r6, [r5]           // DataManager
  ldr r1, [r4, #0x1c]
  ldr r2, [r4, #0x28]
  cmp r1, #0
  beq sv_0
  cmp r1, #1
  beq sv_1
  cmp r1, #2
  beq sv_2
  cmp r1, #3
  beq sv_3
  cmp r1, #4
  beq sv_4
  cmp r1, #5
  beq sv_done
sv_wait:
  mov r0, #0
  pop {r3-r7, pc}
sv_0:                    // the Pokemon is in the party / box: tell the host
  mov r1, #1
sv_set:
  str r1, [r4, #0x1c]
  b sv_wait
sv_1:
  cmp r2, #3
  beq sv_stop
  cmp r2, #1
  bne sv_wait
  ldr r7, [r6, #0x18]
  mov r0, r7
  ldr ip, =0x465230
  blx ip
  ldr r1, [r6]
  add r1, r1, #0xeb0
  mov r0, r7
  ldr ip, =0x46511c
  blx ip
  ldr r1, [r5, #0x14]
  mov r0, r6
  ldr ip, =0x1e7554      // first half of the save: write the inactive copy
  blx ip
  mov r1, #2
  b sv_set
sv_2:
  mov r1, sp
  mov r0, r6
  ldr ip, =0x1e74e4
  blx ip
  cmp r0, #0
  beq sv_wait
  ldrb r0, [sp]
  cmp r0, #0
  moveq r1, #3
  movne r1, #7
  b sv_set
sv_3:
  cmp r2, #3
  beq sv_drop
  cmp r2, #2
  bne sv_wait
  ldr r1, [r5, #0x14]
  mov r0, r6
  ldr ip, =0x45d70c      // second half: make that copy the active one
  blx ip
  mov r1, #4
  b sv_set
sv_drop:                 // like a failed first half
  mov r0, #0
  strb r0, [r6, #0x204]
  ldr r0, [r6]
  ldr ip, =0x115ccc
  blx ip
sv_stop:
  mov r1, #6
  b sv_set
sv_4:
  mov r1, sp
  mov r0, r6
  ldr ip, =0x1e72d8
  blx ip
  cmp r0, #0
  beq sv_wait
  ldrb r0, [sp]
  str r0, [r4, #0x2c]    // error of the second half
  mov r1, #5
  str r1, [r4, #0x1c]
sv_done:
  mov r0, #1
  pop {r3-r7, pc}
the_end:
'''
names=['start_trade','update','game_ctor','game_free','nothing','send_all','recv_any','linked','net_error','my_index','zero','save_poll','the_end']
pool={}
def lit(m):
    v=int(m.group(2),16); pool.setdefault(v,'lit_%x'%v); return 'ldr %s, %s'%(m.group(1),pool[v])
def expand(s):
    out=[]
    for part in s.split('.ltorg'):
        pool.clear(); p=re.sub(r'ldr (\w+), =(0x[0-9a-f]+)',lit,part)
        i=len(out)
        for v,l in list(pool.items()): p=re.sub(r'\b%s\b'%l,'%s_%d'%(l,i),p)
        p+='\n'+'\n'.join('%s_%d: .word 0x%x'%(l,i,v) for v,l in pool.items())
        out.append(p)
    return '\n'.join(out)
s=expand(re.sub(r'//.*','',SRC).replace('the_end:',''))
ks=Ks(KS_ARCH_ARM,KS_MODE_ARM)
def asm(t):
    b,_=ks.asm(t,0x100); return bytes(b)
code=asm(s)
t=s+'\n'+'\n'.join('.word %s'%n for n in names if n!='the_end')
full=asm(t)
offs=struct.unpack('<%dI'%(len(names)-1),full[len(code):len(code)+4*(len(names)-1)])
w=struct.unpack('<%dI'%(len(code)//4),code)
print(len(code),{n:hex(o) for n,o in zip(names,offs)})
assert 0x100+len(code)<=0x800
with open('trade_blob.rs','w') as f:
    f.write('const GUEST_CODE: [u32; %d] = [\n'%len(w))
    for i in range(0,len(w),8): f.write('    '+', '.join('0x%04X_%04X'%(x>>16,x&0xffff) for x in w[i:i+8])+',\n')
    f.write('];\n')
    for n,o in zip(names,offs): f.write('const G_%s: u32 = 0x%X;\n'%(n.upper(),o))
