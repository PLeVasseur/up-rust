//! A caller names `up_rust_core::platform::NativeInit`, the crate-private type
//! of the initialization value.
fn main() {
    let _ = core::mem::size_of::<up_rust_core::platform::NativeInit>();
}
