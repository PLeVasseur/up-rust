//! A caller names `prefault` as an associated function of `Native`, with
//! `PlatformInit` in scope. It takes the function as a value and does not call
//! it, so the case holds no `unsafe` code.
use up_rust_core::platform::PlatformInit as _;
use up_rust_core::platform::Native;

fn main() {
    let _prefault = Native::prefault;
}
