//! A caller calls `entropy` on the unit literal `Native`, by its full path,
//! with `PlatformInit` in scope.
use up_rust_core::platform::PlatformInit as _;

fn main() {
    let mut buf = [0_u8; 16];
    let _ = up_rust_core::platform::Native.entropy(&mut buf);
}
