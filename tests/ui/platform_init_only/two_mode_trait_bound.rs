//! A caller passes `NATIVE` to a function bounded by `PlatformInit` as
//! `up_rust::two_mode` re-exports it.
use up_rust::two_mode::PlatformInit;
use up_rust_core::platform::NATIVE;

fn needs_init<T: PlatformInit>(_: &T) {}

fn main() {
    needs_init(&NATIVE);
}
