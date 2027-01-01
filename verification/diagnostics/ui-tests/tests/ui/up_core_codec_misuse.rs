// SPDX-License-Identifier: Apache-2.0
use up_core::wire::{decode_framed, encode_framed, NoEnvelope};

struct NotACodec;
struct NotAnEnvelope;

fn main() {
    let mut buf = [0u8; 16];
    let mut out = 0u32;
    let _ = encode_framed(&NotACodec, &NoEnvelope, &42u32, &mut buf);
    let _ = decode_framed(&NotACodec, &NotAnEnvelope, &buf, &mut out);
}
