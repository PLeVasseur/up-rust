// SPDX-License-Identifier: Apache-2.0
use up_rust::ListenerGuard;

fn use_listener_guard_after_move(guard: ListenerGuard) {
    let moved = guard;
    let _ = guard.id();
    let _ = moved.id();
}

fn main() {
    let _ = use_listener_guard_after_move;
}
