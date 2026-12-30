// SPDX-License-Identifier: Apache-2.0
use std::sync::{Arc, Mutex};
use up_rust::{
    UStatus, UuidGenerator,
    platform::{EntropySource, WallClock},
};
struct Source(Mutex<u64>);
impl WallClock for Source {
    fn now_ms(&self) -> Option<u64> {
        let mut tick = self.0.lock().ok()?;
        *tick = tick.checked_add(1)?;
        Some(*tick)
    }
}
impl EntropySource for Source {
    fn fill_u64(&self) -> Result<u64, UStatus> {
        Ok(17)
    }
}
pub(super) fn generator() -> UuidGenerator {
    let source = Arc::new(Source(Mutex::new(1_700_000_000_000)));
    UuidGenerator::with_providers(source.clone(), source)
}
