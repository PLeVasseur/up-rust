/* Exact model: QEMU 9.0.2 mps2-an500, one privileged Cortex-M7.
 * Source obligations: crate README.md. No third-party vector/startup input.
 * ISA premises: ARMv7-M special registers, reset/exception vector semantics,
 * SCB VTOR/CPACR, DSB/ISB. MMIO addresses are fixed architected SCB registers.
 */
.syntax unified
.cpu cortex-m7
.thumb

/* The linker fixes this 1024-byte vector table at zero with 1024 alignment.
 * A reset MSP plus exactly 255 entries covers core and 240 external slots.
 * Slots14 (PendSV) and24 (Timer0 IRQ8) return through fixed SDK bridges.
 * All other nonreserved entries are terminal.
 */
.section .up_sdk_vectors,"a",%progbits
.balign 1024
.global __up_sdk_vector_table
.type __up_sdk_vector_table,%object
__up_sdk_vector_table:
.word __up_sdk_stack_top
.word __up_sdk_reset
.rept 5
.word __up_sdk_terminal_fault
.endr
.rept 4
.word 0
.endr
.word __up_sdk_svc /* owned SVCall: delivery return gate (CALLBACK-001), unreachable */
.word __up_sdk_terminal_fault /* DebugMonitor */
.word 0
.word __up_sdk_pendsv /* owned PendSV */
.word __up_sdk_terminal_fault /* SysTick */
.rept 8
.word __up_sdk_terminal_fault
.endr
.word __up_sdk_timer0 /* external IRQ8, vector slot24 */
.rept 231
.word __up_sdk_terminal_fault
.endr
.size __up_sdk_vector_table, . - __up_sdk_vector_table

.section .up_sdk_start,"ax",%progbits
.balign 4
.global __up_sdk_reset
.type __up_sdk_reset,%function
.thumb_func
__up_sdk_reset:
    cpsid i
    ldr sp, =__up_sdk_stack_top
    movs r0, #0
    msr CONTROL, r0
    isb
    mrs r1, CONTROL
    tst r1, #3
    bne __up_sdk_terminal_fault

    /* Enable CP10/CP11 before any hard-float-ABI Rust code can run. */
    ldr r0, =0xe000ed88
    ldr r1, [r0]
    orr r1, r1, #0x00f00000
    str r1, [r0]
    dsb
    isb

    /* Explicit exception ABI: 8-byte stack alignment and automatic EAGER
     * low-FP preservation (FPCCR.ASPEN=1, LSPEN=0). Hardware then writes an
     * interrupted active FP context (s0-s15, FPSCR) into the extended frame at
     * entry, so no lazy-preservation state (LSPACT/FPCAR) would be pending if
     * the owned delivery gate (unreachable in this revision, see the delivery
     * section) re-targeted an exception return; the C handler still preserves
     * high FP and integer callee-saved regs. Read back below. */
    ldr r0, =0xe000ed14
    ldr r1, [r0]
    orr r1, r1, #0x200
    str r1, [r0]
    ldr r0, =0xe000ef34
    ldr r1, [r0]
    bic r1, r1, #0x40000000
    orr r1, r1, #0x80000000
    str r1, [r0]
    dsb
    isb
    ldr r1, [r0]
    and r1, r1, #0xc0000000
    cmp r1, #0x80000000
    bne __up_sdk_terminal_fault

    /* Data load/store bounds are aligned linker extents in separate banks.
     * No Rust value/reference exists before this exact compiler image is copied.
     */
    ldr r0, =__up_sdk_sidata
    ldr r1, =__up_sdk_sdata
    ldr r2, =__up_sdk_edata
.Lup_copy_data:
    cmp r1, r2
    bhs .Lup_bss_begin
    ldr r3, [r0], #4
    str r3, [r1], #4
    b .Lup_copy_data
.Lup_bss_begin:
    ldr r1, =__up_sdk_sbss
    ldr r2, =__up_sdk_ebss
    movs r3, #0
.Lup_zero_bss:
    cmp r1, r2
    bhs .Lup_enter
    str r3, [r1], #4
    b .Lup_zero_bss
.Lup_enter:
    ldr r0, =0xe000ed08
    ldr r1, =__up_sdk_vector_table
    str r1, [r0]
    dsb
    isb
    ldr r2, [r0]
    cmp r1, r2
    bne __up_sdk_terminal_fault
    /* Global PRIMASK stays masked through core device/clock initialization.
     * The boot shim enables it only after initialize returns true. The linker
     * supplies the actual reservation, not an inferred stack-use bound. */
    ldr r0, =__up_sdk_stack_bytes
    bl __up_sdk_boot_v1
    b __up_sdk_terminal_fault
.size __up_sdk_reset, . - __up_sdk_reset

/* PendSV is maskable by PRIMASK. Hardware preserves r0-r3/r12/LR/PC/xPSR
 * and the active low FP context; CCR.STKALIGN keeps an 8-byte entry stack.
 * Save interrupted r4 plus EXC_RETURN as an 8-byte pair. The C ABI preserves
 * r4-r11 and s16-s31. Returning EXC_RETURN through PC restores the hardware
 * frame (including any alignment word/FP state), not an ordinary branch. */
.global __up_sdk_pendsv
.type __up_sdk_pendsv,%function
.thumb_func
__up_sdk_pendsv:
    push {r4, lr}
    bl __up_sdk_software_interrupt_v1
    pop {r4, lr}
    b __up_sdk_delivery_epilogue
.size __up_sdk_pendsv, . - __up_sdk_pendsv

/* Timer0 IRQ8 shares the exact PendSV preemption priority configured and
 * read back by core initialization. Neither wrapper can preempt the other.
 * Hardware and C preserve the same integer/FP ABI described for PendSV. */
.global __up_sdk_timer0
.type __up_sdk_timer0,%function
.thumb_func
__up_sdk_timer0:
    push {r4, lr}
    bl __up_sdk_timer_interrupt_v1
    pop {r4, lr}
    b __up_sdk_delivery_epilogue
.size __up_sdk_timer0, . - __up_sdk_timer0

/* ---- SDK-owned thread-mode delivery path (CALLBACK-001), unreachable -----
 * Core never grants the delivery token in this revision (R4-01):
 * __up_sdk_delivery_begin_v1 always returns false, so the epilogue below
 * always returns to the interrupted context through its `bx lr`, and the
 * trampoline, the SVCall gate and the pass/finish paths after it are never
 * entered; __up_sdk_delivery_run_v1 delivers nothing. Owned dispatch runs no
 * installed route hook and no hook runs on an interrupted thread's stack:
 * recorded wake requests run only in TransportRuntime::deliver_deferred_wakes,
 * called from the application's own context (R5-01). The code stays linked
 * and unchanged. The rest of this section states the invariant it would keep
 * if a token were granted; that is no claim that the path executes, and no
 * execution or stack qualification.
 *
 * With a token, the dispatch epilogue would re-target its own exception
 * return into the SDK trampoline below, in Thread mode with PRIMASK clear and
 * no SDK mask, while the interrupted thread's complete hardware frame F stays
 * saved above it. The trampoline would call __up_sdk_delivery_run_v1, then
 * its SVC would enter the owned SVCall gate, which (unpreemptible by owned
 * dispatch) either starts another pass or returns through F with the
 * interrupted EXC_RETURN, the architectural restore of r0-r3/r12/lr/pc/xPSR
 * (including IT/ICI state) and any FP frame. r4-r11 and s16-s31 are preserved
 * by the C callees.
 *
 * __up_sdk_delivery_saved: [0] interrupted EXC_RETURN, [4] address of F.
 * Written only by the epilogue when it receives the delivery token (never, in
 * this revision); read only by the SVCall gate while that token is held. */
.section .bss.up_sdk_delivery,"aw",%nobits
.balign 8
.global __up_sdk_delivery_saved
.type __up_sdk_delivery_saved,%object
__up_sdk_delivery_saved:
.space 8
.size __up_sdk_delivery_saved, 8
.section .up_sdk_start,"ax",%progbits
.thumb
.balign 4

/* Shared dispatch epilogue. Entry: Handler mode at the owned dispatch
 * priority, SP = F (the exception frame of the interrupted thread; wrapper
 * pushes already popped), lr = EXC_RETURN, r4-r11 interrupted values.
 * r0-r3/r12 are reloaded from F by any exception return and are free. */
.global __up_sdk_delivery_epilogue
.type __up_sdk_delivery_epilogue,%function
.thumb_func
__up_sdk_delivery_epilogue:
    push {r4, lr}
    bl __up_sdk_delivery_begin_v1
    pop {r4, lr}
    tst r0, #0xff
    bne .Lup_delivery_token
    bx lr
.Lup_delivery_token:
    /* Owned dispatch never nests and only interrupts Thread mode on MSP
     * (CONTROL=0 at reset, never changed). Admit exactly EXC_RETURN F9
     * (basic) or E9 (extended FP) frames; anything else is terminal. */
    ldr r1, =0xfffffff9
    cmp lr, r1
    beq .Lup_delivery_admitted
    ldr r1, =0xffffffe9
    cmp lr, r1
    bne __up_sdk_terminal_fault
.Lup_delivery_admitted:
    ldr r1, =__up_sdk_delivery_saved
    str lr, [r1]
    mov r2, sp
    str r2, [r1, #4]
    b __up_sdk_delivery_enter
.size __up_sdk_delivery_epilogue, . - __up_sdk_delivery_epilogue

/* Exception-return gate into the trampoline. Entry: Handler mode, SP = F
 * (8-byte aligned by CCR.STKALIGN). Writes one basic frame [r0 r1 r2 r3 r12
 * lr ReturnAddress xPSR] in the 32 bytes below F and returns to Thread/MSP
 * with a basic frame: hardware pops exactly those 32 bytes, so the trampoline
 * starts at SP == F with xPSR = T only (IPSR 0, no IT/ICI, no align word) and
 * CONTROL.FPCA = 0. Nothing at or above F is written. */
.global __up_sdk_delivery_enter
.type __up_sdk_delivery_enter,%function
.thumb_func
__up_sdk_delivery_enter:
    sub sp, sp, #32
    movs r1, #0
    str r1, [sp, #0]
    str r1, [sp, #4]
    str r1, [sp, #8]
    str r1, [sp, #12]
    str r1, [sp, #16]
    str r1, [sp, #20]
    ldr r1, =__up_sdk_delivery_trampoline
    bic r1, r1, #1
    str r1, [sp, #24]
    mov r1, #0x01000000
    str r1, [sp, #28]
    ldr lr, =0xfffffff9
    bx lr
.size __up_sdk_delivery_enter, . - __up_sdk_delivery_enter

/* Thread-mode delivery trampoline. Entered only by __up_sdk_delivery_enter's
 * exception return, which no granted token reaches in this revision (see
 * above). Its body calls __up_sdk_delivery_run_v1, which delivers nothing: no
 * route hook runs here. If entered, it would run unmasked and preemptible by
 * owned dispatch (whose epilogue would then find the token held and return
 * normally). The SVCall gate never returns to the following branch. */
.global __up_sdk_delivery_trampoline
.type __up_sdk_delivery_trampoline,%function
.thumb_func
__up_sdk_delivery_trampoline:
    bl __up_sdk_delivery_run_v1
    svc #0
.Lup_delivery_after_svc:
    b __up_sdk_terminal_fault
.size __up_sdk_delivery_trampoline, . - __up_sdk_delivery_trampoline

/* Owned SVCall delivery return gate. SVCall priority 0 is above the equal
 * 0x80 dispatch priority (written and read back by core initialization), so
 * no owned dispatcher runs until this gate's exception return. Admits only
 * the trampoline's SVC from Thread/MSP whose frame sits directly below the
 * recorded F; everything else is terminal. */
.global __up_sdk_svc
.type __up_sdk_svc,%function
.thumb_func
__up_sdk_svc:
    ldr r1, =0xfffffff9
    cmp lr, r1
    beq .Lup_svc_basic
    ldr r1, =0xffffffe9
    cmp lr, r1
    bne __up_sdk_terminal_fault
    movs r3, #104
    b .Lup_svc_check
.Lup_svc_basic:
    movs r3, #32
.Lup_svc_check:
    ldr r1, [sp, #28]
    tst r1, #0x200
    bne __up_sdk_terminal_fault
    ldr r1, [sp, #24]
    ldr r2, =.Lup_delivery_after_svc
    bic r2, r2, #1
    cmp r1, r2
    bne __up_sdk_terminal_fault
    add r1, sp, r3
    ldr r2, =__up_sdk_delivery_saved
    ldr r2, [r2, #4]
    cmp r1, r2
    bne __up_sdk_terminal_fault
    push {r3, lr}
    bl __up_sdk_delivery_continue_v1
    pop {r3, lr}
    tst r0, #0xff
    beq .Lup_svc_finish
    cmp r3, #32
    beq __up_sdk_delivery_again_basic
    b __up_sdk_delivery_again_ext
.Lup_svc_finish:
    cmp r3, #32
    beq __up_sdk_delivery_leave_basic
    b __up_sdk_delivery_leave_ext
.size __up_sdk_svc, . - __up_sdk_svc

/* Another pass. Discard this SVC frame (SP == F) and rebuild the trampoline
 * frame below F exactly as __up_sdk_delivery_enter does. */
.global __up_sdk_delivery_again_basic
.type __up_sdk_delivery_again_basic,%function
.thumb_func
__up_sdk_delivery_again_basic:
    add sp, sp, #32
    b __up_sdk_delivery_enter
.size __up_sdk_delivery_again_basic, . - __up_sdk_delivery_again_basic

.global __up_sdk_delivery_again_ext
.type __up_sdk_delivery_again_ext,%function
.thumb_func
__up_sdk_delivery_again_ext:
    add sp, sp, #104
    b __up_sdk_delivery_enter
.size __up_sdk_delivery_again_ext, . - __up_sdk_delivery_again_ext

/* Finish. Discard this SVC frame (SP == F) and return through F with the
 * interrupted EXC_RETURN: the hardware restores the interrupted context. With
 * eager FP preservation an extended F already holds its s0-s15/FPSCR. */
.global __up_sdk_delivery_leave_basic
.type __up_sdk_delivery_leave_basic,%function
.thumb_func
__up_sdk_delivery_leave_basic:
    add sp, sp, #32
    ldr r1, =__up_sdk_delivery_saved
    ldr lr, [r1]
    bx lr
.size __up_sdk_delivery_leave_basic, . - __up_sdk_delivery_leave_basic

.global __up_sdk_delivery_leave_ext
.type __up_sdk_delivery_leave_ext,%function
.thumb_func
__up_sdk_delivery_leave_ext:
    add sp, sp, #104
    ldr r1, =__up_sdk_delivery_saved
    ldr lr, [r1]
    bx lr
.size __up_sdk_delivery_leave_ext, . - __up_sdk_delivery_leave_ext

/* NMI/HardFault and every other IRQ stay in this terminal leaf even if they
 * interrupt an incomplete metadata operation. No return, callback or memory
 * access follows. Terminal fault containment is not a production recovery
 * protocol or a no-panic/progress guarantee. */
.global __up_sdk_terminal_startup
.type __up_sdk_terminal_startup,%function
.thumb_func
__up_sdk_terminal_startup:
.global __up_sdk_terminal_fault
.type __up_sdk_terminal_fault,%function
.thumb_func
__up_sdk_terminal_fault:
    b __up_sdk_terminal_fault
.size __up_sdk_terminal_fault, . - __up_sdk_terminal_fault

.size __up_sdk_terminal_startup, . - __up_sdk_terminal_startup
