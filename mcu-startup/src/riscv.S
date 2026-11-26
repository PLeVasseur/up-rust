/* Exact model: QEMU 9.0.2 sifive_e,revb=on, sole hart 0, M-mode reset.
 * Source obligations: crate README.md. ISA premises: RISC-V RV32IMAC,
 * machine CSRs mhartid/mstatus/mie/mtvec and fence; source owns all trap paths.
 */
.section .up_sdk_start,"ax",@progbits
.balign 4
.global __up_sdk_reset
.type __up_sdk_reset,@function
__up_sdk_reset:
    /* Boot ROM enters M-mode at 0x20010000. Install terminal trap immediately;
     * no code here accesses SDK state before data/BSS initialization.
     */
    csrci mstatus, 8
    la t0, __up_sdk_terminal_trap
    csrw mtvec, t0
    csrr t1, mtvec
    bne t0, t1, __up_sdk_terminal_trap
    csrw mie, zero
    csrw mscratch, zero
    csrr t0, mhartid
    bnez t0, __up_sdk_terminal_trap
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    la sp, __up_sdk_stack_top
    /* TLS is forbidden; keep its ABI-fixed register deterministic. */
    mv tp, zero

    la t0, __up_sdk_sidata
    la t1, __up_sdk_sdata
    la t2, __up_sdk_edata
.Lup_copy_data:
    bgeu t1, t2, .Lup_bss_begin
    lw t3, 0(t0)
    sw t3, 0(t1)
    addi t0, t0, 4
    addi t1, t1, 4
    j .Lup_copy_data
.Lup_bss_begin:
    la t1, __up_sdk_sbss
    la t2, __up_sdk_ebss
.Lup_zero_bss:
    bgeu t1, t2, .Lup_enter
    sw zero, 0(t1)
    addi t1, t1, 4
    j .Lup_zero_bss
.Lup_enter:
    fence iorw, iorw
    /* Install the owned dispatcher only after Rust storage and stack exist.
     * Global MIE remains zero; core initialization configures the individual
     * MSIE/MTIE sources before the boot shim permits global interrupt entry. */
    la t0, __up_sdk_interrupt_trap
    csrw mtvec, t0
    csrr t1, mtvec
    bne t0, t1, __up_sdk_terminal_trap
    la a0, __up_sdk_stack_bytes
    call __up_sdk_boot_v1
    j __up_sdk_terminal_trap
.size __up_sdk_reset, . - __up_sdk_reset

.balign 4
.global __up_sdk_terminal_startup
.type __up_sdk_terminal_startup,@function
__up_sdk_terminal_startup:
.global __up_sdk_terminal_trap
.type __up_sdk_terminal_trap,@function
__up_sdk_terminal_trap:
    /* No Rust, stack, memory, return, callback or cause-dependent dispatch. */
    j __up_sdk_terminal_trap
.size __up_sdk_terminal_trap, . - __up_sdk_terminal_trap
.size __up_sdk_terminal_startup, . - __up_sdk_terminal_startup

/* Full asynchronous RV32 C-ABI bridge. M-mode trap entry clears MIE and saves
 * the interrupted MIE in MPIE. There is no nesting: the Rust handler never
 * enables MIE. Preserve all caller-clobbered regs plus mepc/mstatus before
 * making a C call. mscratch is exclusively owned as the entry t0 scratch;
 * checking cause before the stack access keeps unexpected traps memory-free.
 * s0-s11 are preserved by the C callee;
 * gp/tp are ABI-fixed and unchanged. RV32IMAC has no floating-point registers.
 * The 80-byte frame is 16-byte aligned and lives in the owned reserved stack. */
.balign 4
.global __up_sdk_interrupt_trap
.type __up_sdk_interrupt_trap,@function
__up_sdk_interrupt_trap:
    /* Save interrupted t0 without memory, then admit only interrupt codes3 and7.
     * mscratch is initialized/owned by this startup; no SDK or ABI uses it. */
    csrrw t0, mscratch, t0
    csrr t0, mcause
    bgez t0, __up_sdk_terminal_trap
    slli t0, t0, 1
    addi t0, t0, -6
    beqz t0, .Lup_admitted_irq
    addi t0, t0, -8
    bnez t0, __up_sdk_terminal_trap
.Lup_admitted_irq:
    addi sp, sp, -80
    sw ra, 0(sp)
    csrr t0, mscratch
    sw t0, 4(sp)
    csrw mscratch, zero
    sw t1, 8(sp)
    sw t2, 12(sp)
    sw a0, 16(sp)
    sw a1, 20(sp)
    sw a2, 24(sp)
    sw a3, 28(sp)
    sw a4, 32(sp)
    sw a5, 36(sp)
    sw a6, 40(sp)
    sw a7, 44(sp)
    sw t3, 48(sp)
    sw t4, 52(sp)
    sw t5, 56(sp)
    sw t6, 60(sp)
    csrr t0, mepc
    sw t0, 64(sp)
    csrr t0, mstatus
    sw t0, 68(sp)
    /* Cause is read only after a0/t0/t1 and the complete interrupted state
     * have been saved. The pre-stack check admitted exactly MSIP or MTIP. */
    csrr t0, mcause
    andi t0, t0, 7
    li t1, 3
    beq t0, t1, .Lup_software_irq
    call __up_sdk_timer_interrupt_v1
    j .Lup_restore_irq
.Lup_software_irq:
    call __up_sdk_software_interrupt_v1
.Lup_restore_irq:
    /* SDK-owned thread-mode delivery decision (CALLBACK-001): MIE is still
     * clear and no dispatcher can nest, so the token decision is atomic here.
     * Core never grants the token in this revision (R4-01): the branch is not
     * taken, and the trap returns through the restore that follows. */
    call __up_sdk_delivery_begin_v1
    andi a0, a0, 0xff
    bnez a0, .Lup_enter_delivery
    lw t0, 64(sp)
    csrw mepc, t0
    lw t0, 68(sp)
    csrw mstatus, t0
    lw ra, 0(sp)
    lw t0, 4(sp)
    lw t1, 8(sp)
    lw t2, 12(sp)
    lw a0, 16(sp)
    lw a1, 20(sp)
    lw a2, 24(sp)
    lw a3, 28(sp)
    lw a4, 32(sp)
    lw a5, 36(sp)
    lw a6, 40(sp)
    lw a7, 44(sp)
    lw t3, 48(sp)
    lw t4, 52(sp)
    lw t5, 56(sp)
    lw t6, 60(sp)
    addi sp, sp, 80
    mret
.Lup_enter_delivery:
    /* Unreachable in this revision (no token is granted). With a token it
     * would keep the complete 80-byte interrupted frame at sp and return into
     * the SDK trampoline instead. An admitted interrupt is taken only with
     * MIE=1, so the saved mstatus has MPP=M and MPIE=1: mret would enter the
     * trampoline in M-mode with MIE=1, its sp equal to this frame's base. */
    lw t0, 68(sp)
    csrw mstatus, t0
    la t0, __up_sdk_delivery_trampoline
    csrw mepc, t0
    mret
.size __up_sdk_interrupt_trap, . - __up_sdk_interrupt_trap

/* SDK-owned delivery trampoline (CALLBACK-001), unreachable in this revision:
 * core never grants the delivery token (R4-01), so the trap bridge never
 * enters it, and __up_sdk_delivery_run_v1 delivers nothing; no route hook runs
 * here or on any interrupted stack. Recorded wake requests run only in
 * TransportRuntime::deliver_deferred_wakes, from the application's own context
 * (R5-01). The code stays linked and unchanged; what follows is the invariant
 * it would keep if entered, not a claim that it executes or an execution or
 * stack qualification. It would be entered only by the trap bridge's (or its
 * own) mret: M-mode, MIE=1, no SDK mask, sp = base of the preserved
 * 16-byte-aligned 80-byte interrupted frame. s0-s11 hold interrupted values (C
 * callees preserve them; gp/tp unchanged). It could be preempted by owned
 * dispatch, whose bridge would then find the delivery token held and return
 * normally. With MIE clear the token decision cannot race dispatch; MIE is
 * re-enabled only by mret from the saved mstatus (MPP=M, MPIE=1, MIE=0), for
 * another pass or the interrupted pc. */
.balign 4
.global __up_sdk_delivery_trampoline
.type __up_sdk_delivery_trampoline,@function
__up_sdk_delivery_trampoline:
    call __up_sdk_delivery_run_v1
    csrci mstatus, 8
    call __up_sdk_delivery_continue_v1
    andi a0, a0, 0xff
    lw t0, 68(sp)
    csrw mstatus, t0
    beqz a0, .Lup_delivery_finish
    la t0, __up_sdk_delivery_trampoline
    csrw mepc, t0
    mret
.Lup_delivery_finish:
    lw t0, 64(sp)
    csrw mepc, t0
    lw ra, 0(sp)
    lw t0, 4(sp)
    lw t1, 8(sp)
    lw t2, 12(sp)
    lw a0, 16(sp)
    lw a1, 20(sp)
    lw a2, 24(sp)
    lw a3, 28(sp)
    lw a4, 32(sp)
    lw a5, 36(sp)
    lw a6, 40(sp)
    lw a7, 44(sp)
    lw t3, 48(sp)
    lw t4, 52(sp)
    lw t5, 56(sp)
    lw t6, 60(sp)
    addi sp, sp, 80
    mret
.size __up_sdk_delivery_trampoline, . - __up_sdk_delivery_trampoline
