<!-- SPDX-License-Identifier: Apache-2.0 -->

> `DIAGNOSTIC_ONLY · qualification_credit = false · PRODUCTION = NO-GO · SILICON_QUALIFICATION = NO-GO · ASIL-B = NO-GO · QEMU_EMULATED_ONLY · PRODUCT_QUALIFICATION_PASS = false`

# `up-rust-diag-binding-loom`

- **Question Answered:** Under exhaustive Loom 0.7.3 DPOR scheduling across 14 concurrency models
  (`counter` × 3, `ring` × 3, `snapshot` × 2, `teardown` × 6), can any schedule tear snapshots,
  corrupt FIFO wrap order, lose last-leave wake debt, or double-destroy `PinnedForeignOwner<T>`?
- **Run Command:** `cargo +1.100.1 test --manifest-path verification/diagnostics/binding-loom/Cargo.toml --offline --locked -- --nocapture`
- **Assumptions:** Bounded 2–3 thread histories under Loom 0.7.3's C11 atomic approximation.
- **Blind Spots:** Hardware store-buffer/DMA cache-coherency errata, >3-thread contention storms,
  and physical ECU silicon qualification.
