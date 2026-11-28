//! A caller passes `Native::default()` and a copy of `NATIVE` to a function
//! bounded by `PlatformInit`.
use up_rust_core::platform::{Native, PlatformInit, NATIVE};

fn needs_init<T: PlatformInit>(_: &T) {}

fn main() {
    needs_init(&Native::default());
    let copy = NATIVE;
    needs_init(&copy);
}
