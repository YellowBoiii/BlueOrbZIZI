# ARM routine of coop_warp.rs ADD_ALLIES: fn(ev, DataManager, trainer id or 0, EventManager) -> 1
import sys; sys.path.insert(0,'../../pvpl/ks')
from keystone import *
SRC='''
push {r4-r9, lr}
sub sp, sp, #12
add r4, r0, #0x30
mov r5, r1
mov r6, r2
mov r0, r3
ldr ip, =0x12bb54
blx ip
mov r7, r0
mov r8, #0x54
party:
mov r0, #0x1c
mov r1, r7
ldr ip, =0x123480
blx ip
cmp r0, #0
beq fail
mov r1, r7
ldr ip, =0x112a04
blx ip
str r0, [r4, r8]
add r8, r8, #4
cmp r8, #0x5c
blo party
ldr r0, =0x180
mov r1, r7
ldr ip, =0x123480
blx ip
cmp r0, #0
beq fail
ldr ip, =0x465098
blx ip
str r0, [r4, #0x64]
ldr r0, [r4, #0x120]
cmp r0, #0
bne have
mov r0, #0xc00
mov r1, r7
ldr ip, =0x12344c
blx ip
str r0, [r4, #0x120]
have:
cmp r6, #0
beq wild
mov r0, #0x38
mov r1, r7
ldr ip, =0x123480
blx ip
cmp r0, #0
beq fail
mov r1, r7
ldr ip, =0x1f036c
blx ip
str r0, [r4, #0x78]
str r6, [sp]
str r7, [sp, #4]
ldr r3, [r4, #0x58]
mov r2, #3
mov r1, r5
mov r0, r4
ldr ip, =0x3675cc
blx ip
b ok
wild:
ldr r0, [r4, #0x58]
ldr r1, [r4, #0x50]
ldr ip, =0x3b6428
blx ip
ok:
mov r0, #1
b out
fail:
mov r0, #0
out:
add sp, sp, #12
pop {r4-r9, pc}
.ltorg
'''
b,_=Ks(KS_ARCH_ARM,KS_MODE_ARM).asm(SRC,0)
import struct
w=[struct.unpack_from('<I',bytes(b),i)[0] for i in range(0,len(b),4)]
print(len(w))
for i in range(0,len(w),8): print('    '+' '.join('0x%04X_%04X,'%(x>>16,x&0xffff) for x in w[i:i+8]))
from capstone import *
for i in Cs(CS_ARCH_ARM,CS_MODE_ARM).disasm(bytes(b),0): 
    if i.address<0x30 or i.mnemonic in('blx',): print(hex(i.address),i.mnemonic,i.op_str)
