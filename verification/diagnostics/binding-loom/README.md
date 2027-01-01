<!-- SPDX-License-Identifier: Apache-2.0 -->

> `DIAGNOSTIC_ONLY · qualification_credit = false · PRODUCTION = NO-GO · SILICON_QUALIFICATION = NO-GO · ASIL-B = NO-GO · QEMU_EMULATED_ONLY · PRODUCT_QUALIFICATION_PASS = false`

# `up-rust-diag-binding-loom`

- Loom 0.7.3 exhaustively explores 31 concurrency models using DPOR. They cover counter
  updates (`counter` × 5), FIFO wraparound (`ring` × 3), slot reuse, wakeups, and shared
  `try_split` reclaim (`slot_pool` × 5), snapshot consistency (`snapshot` × 5), revocation and
  destruction (`teardown` × 10), and one-time initialization (`static_once` × 3).
- Run `cargo +1.100.1 test --manifest-path verification/diagnostics/binding-loom/Cargo.toml --offline --locked --release -- --nocapture`.
- **Assumptions:** Bounded 2–3 thread histories under Loom 0.7.3's C11 atomic approximation.
- **Blind Spots:** Hardware store-buffer/DMA cache-coherency errata, >3-thread contention storms,
  and physical ECU silicon qualification.
