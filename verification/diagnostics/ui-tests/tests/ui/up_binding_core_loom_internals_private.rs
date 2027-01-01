// SPDX-License-Identifier: Apache-2.0
fn main() {
    let _ = core::any::type_name::<up_binding_core::sync::SyncCell<u32>>();
    let _ = core::any::type_name::<up_binding_core::sync::SyncReadPtr<u32>>();
    let _ = up_binding_core::platform::spsc_pool::loom_reset;
    let _ = up_binding_core::loom_model_state;
}
