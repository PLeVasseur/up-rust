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

    static WATCH_ADDR: AtomicUsize = AtomicUsize::new(0);
    static WATCH_SIZE: AtomicUsize = AtomicUsize::new(0);
    static OBSERVED_DEALLOCS: AtomicUsize = AtomicUsize::new(0);
    static OBSERVED_REALLOCS: AtomicUsize = AtomicUsize::new(0);
    static NONZERO_HITS: AtomicUsize = AtomicUsize::new(0);
    static SIZE_MISMATCHES: AtomicUsize = AtomicUsize::new(0);

    fn register_watch(addr: usize, size: usize) {
        assert!(addr != 0 && size > 0, "watched range must be non-empty");
        assert_eq!(WATCH_ADDR.load(Ordering::Acquire), 0, "prior watch active");
        WATCH_SIZE.store(size, Ordering::Relaxed);
        WATCH_ADDR.store(addr, Ordering::Release);
    }

    fn deallocs() -> usize {
        OBSERVED_DEALLOCS.load(Ordering::SeqCst)
    }

    fn audit_registered(ptr: *mut u8, layout: Layout, observed: &AtomicUsize) {
        if ptr.is_null() {
            return;
        }
        let addr = ptr.addr();
        if WATCH_ADDR.load(Ordering::Acquire) != addr {
            return;
        }
        let expected = WATCH_SIZE.load(Ordering::Relaxed);
        if WATCH_ADDR
            .compare_exchange(addr, 0, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        observed.fetch_add(1, Ordering::SeqCst);
        if expected != layout.size() {
            SIZE_MISMATCHES.fetch_add(1, Ordering::SeqCst);
        }
        // SAFETY: Only an explicitly registered allocation whose full `0..expected` capacity was
        // initialized before registration is inspected here, through the live allocator pointer
        // immediately before forwarding to `System`, after retiring the watch above.
        let bytes = unsafe { core::slice::from_raw_parts(ptr, expected.min(layout.size())) };
        if bytes.iter().any(|&b| b != 0) {
            NONZERO_HITS.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct ZeroizeAuditAlloc;

    // SAFETY: Delegates directly to `System`, inspecting only registered known-initialized buffers
    // immediately before deallocation or reallocation and retiring each registration beforehand.
    unsafe impl GlobalAlloc for ZeroizeAuditAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            audit_registered(ptr, layout, &OBSERVED_DEALLOCS);
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            audit_registered(ptr, layout, &OBSERVED_REALLOCS);
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOC: ZeroizeAuditAlloc = ZeroizeAuditAlloc;

    fn watched_vec(prefix: &[u8], cap: usize, keep_len: usize) -> Vec<u8> {
        let mut buf = Vec::with_capacity(cap);
        buf.extend_from_slice(prefix);
        buf.resize(buf.capacity(), b'S');
        buf.truncate(keep_len);
        register_watch(buf.as_ptr().addr(), buf.capacity());
        buf
    }

    fn watch_drop(tok: AuthToken, expected_deallocs: usize) {
        register_watch(tok.as_bytes().as_ptr().addr(), tok.len());
        drop(black_box(tok));
        assert_eq!(deallocs(), expected_deallocs);
    }

    #[test]
    fn auth_token_zeroizes_under_release_dse_and_spare_capacity() {
        OBSERVED_DEALLOCS.store(0, Ordering::SeqCst);
        OBSERVED_REALLOCS.store(0, Ordering::SeqCst);
        NONZERO_HITS.store(0, Ordering::SeqCst);
        SIZE_MISMATCHES.store(0, Ordering::SeqCst);

        // 1. Direct borrowed try_new -> drop under --release DSE.
        let tok = AuthToken::try_new(black_box(SENTINEL.as_slice())).expect("valid token");
        assert_eq!(black_box(tok.as_bytes()), SENTINEL);
        watch_drop(tok, 1);

        // 2. Excess-capacity Vec and String with secret bytes truncated into len..cap.
        let mut hdr_secret = Vec::from(&b"hdr:"[..]);
        hdr_secret.extend_from_slice(black_box(SENTINEL));

        let tok_spare = AuthToken::try_from(black_box(watched_vec(&hdr_secret, 64, 4)))
            .expect("valid truncated vec");
        assert_eq!(deallocs(), 2);
        assert_eq!(tok_spare.as_bytes(), b"hdr:");
        watch_drop(tok_spare, 3);

        let spare_str = String::from_utf8(watched_vec(&hdr_secret, 64, 4)).expect("ascii");
        let tok_str = AuthToken::try_from(black_box(spare_str)).expect("valid truncated string");
        assert_eq!(deallocs(), 4);
        assert_eq!(tok_str.as_bytes(), b"hdr:");
        watch_drop(tok_str, 5);

        // 3. Rejected owned Vec (control char, empty, oversized) and String with spare capacity.
        let mut bad_prefix = Vec::from(black_box(SENTINEL.as_slice()));
        bad_prefix.push(b'\n');
        let cases = [
            (
                bad_prefix.as_slice(),
                64,
                SENTINEL.len().saturating_add(1),
                TokenInputError::ControlCharacter,
            ),
            (SENTINEL.as_slice(), 64, 0, TokenInputError::Empty),
            (
                SENTINEL.as_slice(),
                4200,
                AuthToken::MAX_LEN.saturating_add(1),
                TokenInputError::TooLong,
            ),
        ];
        for (i, (prefix, cap, keep, err)) in cases.into_iter().enumerate() {
            let buf = watched_vec(black_box(prefix), cap, keep);
            assert_eq!(AuthToken::try_from(black_box(buf)), Err(err));
            assert_eq!(deallocs(), 6usize.saturating_add(i));
        }

        let bad_str = String::from_utf8(watched_vec(
            &bad_prefix,
            64,
            SENTINEL.len().saturating_add(1),
        ))
        .expect("ascii");
        assert_eq!(
            AuthToken::try_from(black_box(bad_str)),
            Err(TokenInputError::ControlCharacter)
        );
        assert_eq!(deallocs(), 9);

        // 4. Exact-capacity Vec and Box<[u8]> transfer/drop plus rejected Box<[u8]>.
        let exact_vec = watched_vec(black_box(SENTINEL.as_slice()), 16, 16);
        let addr = exact_vec.as_ptr().addr();
        let tok_vec = AuthToken::try_from(black_box(exact_vec)).expect("valid exact vec");
        assert_eq!(tok_vec.as_bytes().as_ptr().addr(), addr);
        assert_eq!(deallocs(), 9);
        drop(black_box(tok_vec));
        assert_eq!(deallocs(), 10);

        let exact_box: Box<[u8]> = Box::from(&black_box(*SENTINEL)[..]);
        let box_addr = exact_box.as_ptr().addr();
        register_watch(box_addr, exact_box.len());
        let tok_box = AuthToken::try_from(black_box(exact_box)).expect("valid boxed token");
        assert_eq!(tok_box.as_bytes().as_ptr().addr(), box_addr);
        drop(black_box(tok_box));
        assert_eq!(deallocs(), 11);

        let bad_box: Box<[u8]> = bad_prefix.into_boxed_slice();
        register_watch(bad_box.as_ptr().addr(), bad_box.len());
        assert_eq!(
            AuthToken::try_from(black_box(bad_box)),
            Err(TokenInputError::ControlCharacter)
        );
        assert_eq!(deallocs(), 12);

        assert_eq!(OBSERVED_REALLOCS.load(Ordering::SeqCst), 0);
        assert_eq!(NONZERO_HITS.load(Ordering::SeqCst), 0);
        assert_eq!(SIZE_MISMATCHES.load(Ordering::SeqCst), 0);
        assert_eq!(WATCH_ADDR.load(Ordering::Acquire), 0);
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
