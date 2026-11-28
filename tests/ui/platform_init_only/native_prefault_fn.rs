//! A caller names `prefault` as `Native`'s `PlatformInit` method, by its
//! qualified path. It takes the function as a value and does not call it, so
//! the case holds no `unsafe` code.
use up_rust_core::platform::{Native, PlatformInit};

fn main() {
    let _prefault = <Native as PlatformInit>::prefault;
}
