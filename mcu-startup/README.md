# up-rust-mcu-startup

This SDK package owns startup and interrupt entry for the selected emulated
Cortex-M7/AN500 and RV32IMAC/SiFive E rev B models. It depends only on
`up-rust-core`. It initializes RAM, the platform clock and boot resources before
entering an ordinary safe application. The SDK owns interrupt registration,
priorities and exclusion; applications supply no handler or critical section.

These are selected-model implementations. No finite service-latency, complete
application-stack, physical-board, RTOS or ASIL qualification follows from using
this package. Production deadline admission still requires core's timing
qualification. Initialization errors remain errors; boot-resource fields are
not certificates of wall-clock accuracy or entropy quality.

## Application shape

```rust,ignore
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

use up_rust_mcu_startup::{entry, BootResources};

// A real product supplies its boot wall-clock anchor and initialization entropy
// through the supported provisioning path. None/empty here declare absence;
// they do not synthesize time or identity and do not satisfy resource admission.
static BOOT: BootResources = BootResources {
    unix_time_ms: None,
    entropy: &[],
};

entry!(application, &BOOT);

fn application() -> ! {
    // Construct ordinary core setup/roles using static StartupMemory, then
    // enter_runtime. No application service loop is required for MCU service.
    loop {
        core::hint::spin_loop();
    }
}
```

The example is a source shape, not an executable acceptance control. A binary
also supplies its selected non-unwinding panic handler. A panic remains a product
defect even when the panic handler terminates safely.

## Build selection

Use one exact pair and pass the selected link script to the final binary:

| Rust target | Build-wide cfg value | QEMU model |
|---|---|---|
| `thumbv7em-none-eabihf` | `cortex-m7-an500` | `mps2-an500` |
| `riscv32imac-unknown-none-elf` | `riscv32-sifive-e` | `sifive_e,revb=on` |

For an application workspace, a target configuration can contain:

```toml
[target.thumbv7em-none-eabihf]
rustflags = [
  "--cfg", 'up_rust_native32_model="cortex-m7-an500"',
  "-C", "panic=abort",
  "-C", "link-arg=-Tup-rust-mcu.x",
]

[target.riscv32imac-unknown-none-elf]
rustflags = [
  "--cfg", 'up_rust_native32_model="riscv32-sifive-e"',
  "-C", "panic=abort",
  "-C", "link-arg=-Tup-rust-mcu.x",
]
```

The build script copies the exact model's script to Cargo's output directory and
adds that directory to the linker search path. The final application must retain
the qualified optimization/overflow/panic settings; no build here silently sets
a new SDK MSRV or changes existing application profiles. Unsupported target/model
pairs and a non-aborting panic strategy fail compilation. This target-specific
package is built in the MCU lanes, excluded from host-only workspace selections.

## Initialization and ABI invariants

Reset is unique, initializes the actual `.data` and `.bss` image and installs the
reserved aligned stack before any Rust executes. It installs/readbacks VTOR or
direct-mode mtvec while global interrupts remain masked. The private boot shim
obtains a const-evaluated static boot-resource reference and calls core's unsafe
`mcu::initialize(resources, stack_bytes)` exactly once. A false return enters a
memory-free terminal assembly loop. Only true permits the global mask to be
enabled and the ordinary application entry to run. No resource-expression
callback executes during startup.

On M7, reset selects privileged MSP execution, enables CP10/11, sets STKALIGN and
automatic EAGER low-FP preservation (FPCCR.ASPEN=1, LSPEN=0, read back; boot is
refused otherwise). Vector 14 owns PendSV; vector 24 owns Timer0 IRQ8; vector 11
owns SVCall, the delivery return gate below. Core initialization sets/readbacks
the equal PendSV/IRQ8 preemption priority and an SVCall priority strictly above
it before enabling the sources. Each dispatch wrapper saves `{r4, lr}`, calls its
fixed C bridge and continues in the shared delivery epilogue, which returns using
EXC_RETURN. The Arm exception mechanism preserves the basic/low-FP frame and
alignment; the C ABI preserves integer and high-FP callee-saved state. No other
nonreserved vector returns to Rust.

**SDK-owned hook delivery (both targets).** The owned interrupt never runs an
installed route hook. When a deferred hook request exists and no delivery is
active, the dispatch epilogue takes the single delivery token and re-targets its
own exception return (M7: one 32-byte basic frame written below the interrupted
frame F, returned to Thread/MSP with EXC_RETURN `0xFFFFFFF9`; RV32: the 80-byte
frame is kept and `mret` enters the trampoline with the saved MPP=M/MPIE=1). The
trampoline runs the hooks in ordinary thread context with interrupts enabled and
no SDK mask, on the interrupted stack above F. It then enters a return gate that
no owned dispatcher can preempt (M7: `svc #0` to SVCall priority 0, admitted
only from the trampoline at the recorded F; RV32: MIE cleared): another pass if a
request is recorded, otherwise the token is released and the interrupted context
is restored architecturally (M7: exception return through F with the recorded
EXC_RETURN, restoring r0–r3/r12/lr/pc/xPSR including IT/ICI and any eagerly
saved FP state; RV32: the saved registers, mepc and mstatus, then `mret`). Hooks
can therefore preempt ordinary application thread code at any unmasked point,
like a completion thread, and may themselves be preempted by owned dispatch. No
application call to wait, pump or service is needed for delivery. Stack
qualification must add the interrupted frame, trampoline, hook and second
dispatch (or SVC frame plus gate) on top of the deepest thread frame.

On RV32, reset admits hart0 in M-mode, owns gp/sp/tp/mtvec/mscratch and forbids
TLS. Trap entry uses mscratch to save t0 before any memory access. Only exact
machine-software cause `0x80000003` and machine-timer cause `0x80000007` are
admitted. The 80-byte, 16-byte-aligned frame preserves ra, t0–t6, a0–a7, mepc and
trap-entry mstatus. C preserves s0–s11 and fixed gp/tp; RV32IMAC has no FP register
file. The fixed C body is selected after interrupted registers are saved. MIE
remains clear throughout the handler and restoration; mepc is restored unchanged
and `mret` restores the interrupted context, except when the delivery epilogue
re-targets `mret` into the SDK trampoline as described above (the trampoline
later restores the same frame, mepc and mstatus). Every other cause enters a
memory-free terminal loop before a stack access.

These architectural and ABI contracts are platform/dependency lemmas:
[Arm AAPCS32](https://github.com/ARM-software/abi-aa/blob/main/aapcs32/aapcs32.rst),
Arm ARMv7-M DDI0403 exception entry/return and special-register contracts, and
the [RISC-V psABI](https://riscv-non-isa.github.io/riscv-elf-psabi-doc/) and
[privileged ISA](https://docs.riscv.org/reference/isa/priv/machine.html).
Rust axioms come from the Reference's
[assembly](https://doc.rust-lang.org/reference/inline-assembly.html),
[undefined-behavior](https://doc.rust-lang.org/reference/behavior-considered-undefined.html)
and [ABI](https://doc.rust-lang.org/reference/items/functions.html#extern-function-qualifier)
rules. The final image still needs inspection against those contracts; old image
results and the presence of a link anchor are insufficient.

## Memory and remaining image admission

AN500 uses the selected model's 4 MiB code bank and 4 MiB RAM bank. SiFive E rev B
uses the retained 1 MiB XIP code window at `0x20010000` and **16 KiB DTIM** at
`0x80000000`; no larger emulated RAM is assumed. The scripts reserve a real
9216-byte NOLOAD stack at the top of RAM and reject overlapping static storage.
The RV32 reservation consequently leaves at most 12 KiB for static storage.

**9216 bytes is a reservation, not a bound on use.** The complete new application,
initialization, service, route/RPC, notification and interrupt call graph must be
bounded from the final image. Include retained boot/application frames, stack
wait frames, permitted callback/reentry paths and the maximal architectural
exception frame. There is no stack guard supplied by this package. If the changed
image needs more, SDK maintainers must adjust and qualify the actual reservation
within the same real RAM map; reducing route coverage or inventing RAM is not a
qualification result. A compile/link alone cannot close this obligation.

Final admission also checks vector/cause contents, symbols and ABI lowering,
data load extents, stack/static separation, individual source enables and M7
priority readback, initialized clock/service reachability, mask restoration,
panic reachability and unwanted allocation/wide-atomic dependencies. The linker
rejects recognized competing vector/trap/startup/TLS/constructor sections, but
does not claim to prove every possible foreign object's behavior or orphan
section. Fresh source and ELF review establish the actual closed boundary.

Caller-provided safe application logic and wake hooks are not safety lemmas.
Initialization must finish before application code runs, and core may retain no
exclusive internal borrow across a hook. Registered executor hooks and complete
progress/timing qualification remain separate from a synchronous selected image.
