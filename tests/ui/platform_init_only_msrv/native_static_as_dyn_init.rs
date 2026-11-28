//! A caller coerces `&NATIVE` to `&'static dyn PlatformInit`.
use up_rust_core::platform::{PlatformInit, NATIVE};

fn main() {
    let _: &'static dyn PlatformInit = &NATIVE;
}
