//! A caller calls `entropy` on `platform::linux::Native`, with `PlatformInit`
//! in scope.
use up_rust_core::platform::PlatformInit as _;

fn main() {
    let mut buf = [0_u8; 16];
    let _ = up_rust_core::platform::linux::Native.entropy(&mut buf);
}
