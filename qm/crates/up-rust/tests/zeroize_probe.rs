// SPDX-License-Identifier: Apache-2.0
//! Integration probe verifying `AuthToken` leaks zero secret bytes under `--release` DSE and
//! spare-capacity truncation/rejection.
//!
//! Lives in a separate integration test crate from `up-rust` so LLVM compiles `up-rust` against
//! opaque `allockind("free")` `__rust_dealloc` with zero same-crate allocator observer effect.

#![cfg_attr(not(debug_assertions), allow(unsafe_code))]

use up_rust::{AuthToken, TokenInputError};

const SENTINEL: &[u8; 16] = b"SECRET_TOKEN_42!";

#[cfg(not(debug_assertions))]
mod release_allocator_probe {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::hint::black_box;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LEAK_DEALLOC_HITS: AtomicUsize = AtomicUsize::new(0);
    static LEAK_REALLOC_HITS: AtomicUsize = AtomicUsize::new(0);

    struct ZeroizeAuditAlloc;

    fn check_leak(ptr: *mut u8, layout: Layout, counter: &AtomicUsize) {
        if !ptr.is_null() && layout.size() >= SENTINEL.len() {
            // SAFETY: Live allocation slice read immediately before System dealloc/realloc.
            let bytes = unsafe { core::slice::from_raw_parts(ptr, layout.size()) };
            if bytes.windows(SENTINEL.len()).any(|w| w == SENTINEL) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    // SAFETY: Delegates directly to `System` after inspecting live bytes immediately before free.
    unsafe impl GlobalAlloc for ZeroizeAuditAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            check_leak(ptr, layout, &LEAK_DEALLOC_HITS);
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            check_leak(ptr, layout, &LEAK_REALLOC_HITS);
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOC: ZeroizeAuditAlloc = ZeroizeAuditAlloc;

    #[test]
    fn auth_token_zeroizes_under_release_dse_and_spare_capacity() {
        LEAK_DEALLOC_HITS.store(0, Ordering::SeqCst);
        LEAK_REALLOC_HITS.store(0, Ordering::SeqCst);

        // 1. Direct try_new -> drop under --release DSE.
        let tok = AuthToken::try_new(black_box(SENTINEL)).expect("valid token");
        assert_eq!(black_box(tok.as_bytes()), SENTINEL);
        drop(black_box(tok));

        // 2. Excess-capacity Vec with secret bytes truncated into len..cap spare capacity.
        let mut spare = Vec::with_capacity(64);
        spare.extend_from_slice(b"hdr:");
        spare.extend_from_slice(black_box(SENTINEL));
        spare.truncate(4);
        let tok_spare = AuthToken::try_from(black_box(spare)).expect("valid truncated token");
        assert_eq!(tok_spare.as_bytes(), b"hdr:");
        drop(black_box(tok_spare));

        // 3. Rejected owned Vec & String containing secret bytes + trailing newline.
        let mut bad_vec = Vec::with_capacity(64);
        bad_vec.extend_from_slice(black_box(SENTINEL));
        bad_vec.push(b'\n');
        assert_eq!(
            AuthToken::try_from(black_box(bad_vec)),
            Err(TokenInputError::ControlCharacter)
        );
        let mut bad_str = String::with_capacity(64);
        bad_str.push_str(core::str::from_utf8(black_box(SENTINEL)).expect("utf8"));
        bad_str.push('\n');
        assert_eq!(
            AuthToken::try_from(black_box(bad_str)),
            Err(TokenInputError::ControlCharacter)
        );

        // 4. Exact-capacity Box<[u8]> drop.
        let exact_box: Box<[u8]> = Box::from(&black_box(*SENTINEL)[..]);
        let tok_box = AuthToken::try_from(black_box(exact_box)).expect("valid boxed token");
        assert_eq!(tok_box.as_bytes(), SENTINEL);
        drop(black_box(tok_box));

        assert_eq!(LEAK_DEALLOC_HITS.load(Ordering::SeqCst), 0, "dealloc leak");
        assert_eq!(LEAK_REALLOC_HITS.load(Ordering::SeqCst), 0, "realloc leak");
    }
}

#[cfg(debug_assertions)]
#[test]
fn auth_token_spare_capacity_and_rejection_contracts() {
    let mut spare = Vec::with_capacity(64);
    spare.extend_from_slice(b"hdr:");
    spare.extend_from_slice(SENTINEL);
    spare.truncate(4);
    assert_eq!(
        AuthToken::try_from(spare).expect("valid").as_bytes(),
        b"hdr:"
    );
    let mut bad = SENTINEL.to_vec();
    bad.push(b'\n');
    assert_eq!(
        AuthToken::try_from(bad),
        Err(TokenInputError::ControlCharacter)
    );
}
