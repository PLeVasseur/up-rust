//! A caller calls `entropy` on `NATIVE`, with `PlatformInit` in scope.
use up_rust_core::platform::PlatformInit as _;
use up_rust_core::platform::NATIVE;

fn main() {
    let mut buf = [0_u8; 16];
    let _ = NATIVE.entropy(&mut buf);
}
