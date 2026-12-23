# Runs a stream of instructions that tools/fuzz.py has put into the memory, and reports every trap and how it ends.
#
# At NOTES: 16 words for pmpaddr0 to 15, 4 for pmpcfg0 to 3, mstatus, where the stream begins, and at NOTES + 128 what
# registers x1 to x31 hold at the beginning. The stream ends with an ecall.
#
# To the UART, 4 bytes for each number, lowest first: for every trap the number of instructions, mcause, mepc and mtval; at the end
# x1 to x31, and all 4 KB from DATA on.

.equ NOTES, 0x87000000
.equ UART, 0x10000000
.equ SWITCH, 0x00100000
.equ DATA, 0x80008000

.section .text
.globl _start
_start:
    la t0, trap
    csrw mtvec, t0
    la t0, save
    csrw mscratch, t0
    li s0, NOTES
.irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
    lw t0, 4*\n(s0)
    csrw pmpaddr\n, t0
.endr
.irp n, 0,1,2,3
    lw t0, 64+4*\n(s0)
    csrw pmpcfg\n, t0
.endr
    lw t0, 80(s0)
    csrw mstatus, t0
    lw t0, 84(s0)
    csrw mepc, t0
    addi x31, s0, 128
.irp n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    lw x\n, 4*(\n-1)(x31)
.endr
    mret

.balign 4
trap:
    csrrw x31, mscratch, x31
.irp n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    sw x\n, 4*(\n-1)(x31)
.endr
    csrr t0, mscratch
    sw t0, 120(x31)
    csrr a0, minstret
    call put
    csrr a0, mcause
    call put
    csrr a0, mepc
    call put
    csrr a0, mtval
    call put
    csrr t0, mcause
    addi t0, t0, -8
    beqz t0, end
    addi t0, t0, -3
    beqz t0, end
    csrr t0, mepc       # goes on behind the instruction that caused it
    lhu t1, 0(t0)
    andi t1, t1, 3
    addi t1, t1, -3
    addi t0, t0, 2
    bnez t1, 1f
    addi t0, t0, 2
1:  csrw mepc, t0
    csrw mscratch, x31
.irp n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    lw x\n, 4*(\n-1)(x31)
.endr
    mret

end:
    mv s0, x31
    addi s1, x31, 124
1:  lw a0, 0(s0)
    call put
    addi s0, s0, 4
    bne s0, s1, 1b
    li s0, DATA
    li s1, DATA + 4096
1:  lw a0, 0(s0)
    call put
    addi s0, s0, 4
    bne s0, s1, 1b
    li t0, SWITCH
    li t1, 0x5555
    sw t1, 0(t0)
1:  j 1b

put:
    li a1, UART
    li a2, 4
1:  sb a0, 0(a1)
    srli a0, a0, 8
    addi a2, a2, -1
    bnez a2, 1b
    ret

.balign 4
save:
    .space 128

# Room for a stream that is decoded before the start; one that lies elsewhere is decoded on the way.
.balign 4096
.space 16384
