// SPDX-License-Identifier: Apache-2.0
use std::sync::atomic::AtomicU8;
use std::sync::Arc;
use up_rust::transport::spi::ListenerHandle;
use up_rust::{ListenerGuard, ListenerId};

fn forge_listener_guard(id: ListenerId, handle: Arc<dyn ListenerHandle>) -> ListenerGuard {
    ListenerGuard {
        id,
        state: AtomicU8::new(0),
        handle,
    }
}

fn main() {
    let _ = forge_listener_guard;
}
