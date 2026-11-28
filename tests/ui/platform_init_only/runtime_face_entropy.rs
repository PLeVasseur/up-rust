//! A caller holding the runtime face, `&'static dyn Platform`, calls `entropy`
//! on it, with `PlatformInit` in scope.
use up_rust_core::platform::PlatformInit as _;
use up_rust_core::platform::{Platform, NATIVE};

fn f(p: &'static dyn Platform) {
    let mut buf = [0_u8; 16];
    let _ = p.entropy(&mut buf);
}

fn main() {
    f(&NATIVE);
}
