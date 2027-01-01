// SPDX-License-Identifier: Apache-2.0
//! Deterministic Rust-vs-Lean Differential Random Testing (DRT) harness for `up-core`.
//!
//! Generates 800 deterministic randomized and adversarial boundary vectors across hexadecimal
//! conversion, status/priority/message-type/encoding scalars, UUID parsing/ordering/expiry,
//! stateful monotonic UUIDv7 issuance, UUri parsing/canonical rendering/wildcard matching, W3C
//! traceparent policy checks, and full `UAttributes`/`UMessage` validation plus fail-closed TTL
//! and `BootDeadline` anchoring. Evaluates every vector through `up-core` and cross-checks 100%
//! verdict-for-verdict agreement against the compiled Lean 4 `up-core-drt` oracle
//! (`UPProtocol.Spec.Basics.{Hex,Status,UUID,UUri,UAttributes,Registry}` and
//! `UPProtocol.Spec.Safety.Deadlines`).

use std::cmp::Ordering;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use up_core::attributes::{EncodingClass, TraceRules};
use up_core::hex;
use up_core::status::{NonZeroStatusCode, UStatus};
use up_core::time::{BootDeadline, BootMs, DurationMs, EpochMs, TtlMs};
use up_core::uuid::UuidV7State;
use up_core::{
    AuthorityName, EncodingId, EntityId, UAttributesRef, UCode, UMessage, UMessageType, UPriority,
    UStatusCode, UUID, UUri, UuidIssuer,
};

/// Fixed seed (`"UPCOREDR"`) for reproducible deterministic DRT vector generation.
pub const DEFAULT_SEED: u64 = 0x5550_434f_5245_4452;

/// Total deterministic DRT vector count enforced by the harness.
pub const TOTAL_VECTORS: usize = 800;

/// Number of perturbed-input live-oracle negative controls verified per run.
pub const LIVE_NEGATIVE_CONTROLS: usize = 5;

const UNIX_MS_LIMIT: u64 = 1u64 << 48;
const ENTROPY_LIMIT: u64 = 1u64 << 62;

/// Single DRT vector paired with its wire input line and expected Rust verdict line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrtCase {
    /// Stable vector identifier (e.g. `hex_000`).
    pub id: String,
    /// Input line sent to the Lean 4 oracle on stdin.
    pub input: String,
    /// Verdict line computed by `up-core`.
    pub rust_verdict: String,
}

/// One verdict mismatch between `up-core` and the Lean 4 oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// Zero-based index in the corpus.
    pub index: usize,
    /// Vector identifier.
    pub id: String,
    /// Exact input vector sent to the oracle.
    pub input: String,
    /// Verdict produced by `up-core`.
    pub rust_verdict: String,
    /// Verdict produced by the Lean 4 oracle.
    pub lean_verdict: String,
}

/// Summary of a differential cross-check run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrtReport {
    /// Total number of vectors evaluated.
    pub total: usize,
    /// Number of vectors with exact verdict-for-verdict agreement.
    pub matched: usize,
    /// All observed divergences (empty on pass).
    pub divergences: Vec<Divergence>,
}

/// Deterministic SplitMix64 PRNG (zero external dependencies).
#[derive(Debug, Clone)]
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }

    fn next_u8(&mut self) -> u8 {
        let [b0, ..] = self.next_u64().to_le_bytes();
        b0
    }

    fn next_u16(&mut self) -> u16 {
        let [b0, b1, ..] = self.next_u64().to_le_bytes();
        u16::from_le_bytes([b0, b1])
    }

    fn next_u32(&mut self) -> u32 {
        let [b0, b1, b2, b3, ..] = self.next_u64().to_le_bytes();
        u32::from_le_bytes([b0, b1, b2, b3])
    }

    fn next_i32(&mut self) -> i32 {
        i32::from_le_bytes(self.next_u32().to_le_bytes())
    }

    fn range_u64(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            return 0;
        }
        self.next_u64() % bound
    }

    fn range_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next_u64() % (bound as u64)).unwrap_or_default()
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        let idx = self.range_usize(items.len());
        items.get(idx)
    }
}

fn b_str(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

fn opt_u64_in(v: Option<u64>) -> String {
    match v {
        None => "-".to_owned(),
        Some(n) => n.to_string(),
    }
}

fn opt_i32_in(v: Option<i32>) -> String {
    match v {
        None => "-".to_owned(),
        Some(n) => n.to_string(),
    }
}

fn encode_hex_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &b in bytes {
        let pair = hex::encode_byte_lower(b);
        if let Ok(s) = core::str::from_utf8(&pair) {
            out.push_str(s);
        }
    }
    out
}

fn v7_words(unix_ms: u64, rand_a: u16, rand_b: u64) -> (u64, u64) {
    let ms = unix_ms & (UNIX_MS_LIMIT - 1);
    let cnt = u64::from(rand_a & 0x0fff);
    let ent = rand_b & (ENTROPY_LIMIT - 1);
    ((ms << 16) | 0x7000 | cnt, (0b10u64 << 62) | ent)
}

fn prio_from_rank(rank: u8) -> Option<UPriority> {
    match rank {
        1 => Some(UPriority::CS0),
        2 => Some(UPriority::CS1),
        3 => Some(UPriority::CS2),
        4 => Some(UPriority::CS3),
        5 => Some(UPriority::CS4),
        6 => Some(UPriority::CS5),
        7 => Some(UPriority::CS6),
        _ => None,
    }
}

fn encoding_class_str(cls: EncodingClass) -> &'static str {
    match cls {
        EncodingClass::Contract => "contract",
        EncodingClass::Registry => "registry",
        EncodingClass::Reserved => "reserved",
        EncodingClass::PrivateUse => "private_use",
    }
}

// ---------------------------------------------------------------------------
// Category 1: Hex (`UPProtocol.Spec.Basics.Hex`) — 100 vectors
// ---------------------------------------------------------------------------

struct HexParams {
    nib: u8,
    byte: u8,
    u16_val: u16,
    b0: u8,
    b1: u8,
    u16_bytes: Vec<u8>,
    u32_bytes: Vec<u8>,
}

fn eval_hex_case(id: String, p: &HexParams) -> Result<DrtCase, String> {
    let input = format!(
        "hex {id} {} {} {} {} {} {} {}",
        p.nib,
        p.byte,
        p.u16_val,
        p.b0,
        p.b1,
        encode_hex_bytes(&p.u16_bytes),
        encode_hex_bytes(&p.u32_bytes)
    );

    let nib_res = match (
        hex::encode_nibble_lower(p.nib),
        hex::encode_nibble_upper(p.nib),
    ) {
        (Ok(lo), Ok(hi)) => format!("{lo}:{hi}"),
        (Err(_), Err(_)) => "err".to_owned(),
        _ => return Err(format!("hex {id}: lower/upper nibble error disagreement")),
    };

    let bl_arr = hex::encode_byte_lower(p.byte);
    let bu_arr = hex::encode_byte_upper(p.byte);
    let bl = core::str::from_utf8(&bl_arr).map_err(|e| format!("hex {id}: non-utf8 bl: {e}"))?;
    let bu = core::str::from_utf8(&bu_arr).map_err(|e| format!("hex {id}: non-utf8 bu: {e}"))?;

    let (sh_arr, sh_len) = hex::encode_u16_short_upper(p.u16_val);
    let sh_slice = sh_arr
        .get(..sh_len)
        .ok_or_else(|| format!("hex {id}: short hex len out of bounds"))?;
    let sh =
        core::str::from_utf8(sh_slice).map_err(|e| format!("hex {id}: non-utf8 short: {e}"))?;

    let dn = match hex::decode_nibble(p.b0) {
        Ok(v) => v.to_string(),
        Err(_) => "err".to_owned(),
    };
    let db = match hex::decode_byte([p.b0, p.b1]) {
        Ok(v) => v.to_string(),
        Err(_) => "err".to_owned(),
    };
    let du16 = match hex::decode_u16(&p.u16_bytes) {
        Ok(v) => v.to_string(),
        Err(_) => "err".to_owned(),
    };
    let du32 = match hex::decode_u32(&p.u32_bytes) {
        Ok(v) => v.to_string(),
        Err(_) => "err".to_owned(),
    };

    // Internal consistency check on encode_lower_into / decode_into roundtrip for `p.byte`.
    let mut enc_buf = [0u8; 2];
    let mut dec_buf = [0u8; 1];
    let enc_n = hex::encode_lower_into(&[p.byte], &mut enc_buf)
        .map_err(|e| format!("hex {id}: encode_lower_into failed: {e}"))?;
    let dec_n = hex::decode_into(&enc_buf, &mut dec_buf)
        .map_err(|e| format!("hex {id}: decode_into failed: {e}"))?;
    if enc_n != 2 || dec_n != 1 || dec_buf != [p.byte] {
        return Err(format!("hex {id}: slice hex roundtrip mismatch"));
    }

    let rust_verdict =
        format!("hex {id} {nib_res} {bl} {bu} {sh}:{sh_len} {dn} {db} {du16} {du32}");
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_hex_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(100);
    let boundary: Vec<HexParams> = vec![
        HexParams {
            nib: 0,
            byte: 0x00,
            u16_val: 0,
            b0: b'0',
            b1: b'0',
            u16_bytes: b"0".to_vec(),
            u32_bytes: b"0".to_vec(),
        },
        HexParams {
            nib: 9,
            byte: 0x0a,
            u16_val: 15,
            b0: b'9',
            b1: b'a',
            u16_bytes: b"000f".to_vec(),
            u32_bytes: b"0000000f".to_vec(),
        },
        HexParams {
            nib: 10,
            byte: 0x7f,
            u16_val: 16,
            b0: b'A',
            b1: b'f',
            u16_bytes: b"fFfF".to_vec(),
            u32_bytes: b"DEADbeef".to_vec(),
        },
        HexParams {
            nib: 15,
            byte: 0x80,
            u16_val: 255,
            b0: b'f',
            b1: b'F',
            u16_bytes: b"".to_vec(),
            u32_bytes: b"".to_vec(),
        },
        HexParams {
            nib: 16,
            byte: 0xff,
            u16_val: 256,
            b0: b'g',
            b1: b'0',
            u16_bytes: b"10000".to_vec(),
            u32_bytes: b"123456789".to_vec(),
        },
        HexParams {
            nib: 255,
            byte: 0xa5,
            u16_val: 4095,
            b0: b'G',
            b1: b'9',
            u16_bytes: b"-1".to_vec(),
            u32_bytes: b"0x10".to_vec(),
        },
        HexParams {
            nib: 17,
            byte: 0x5a,
            u16_val: 4096,
            b0: b'/',
            b1: b':',
            u16_bytes: b"12 3".to_vec(),
            u32_bytes: vec![b'a', b'b', 0xff],
        },
        HexParams {
            nib: 1,
            byte: 0x10,
            u16_val: 65535,
            b0: b'@',
            b1: b'`',
            u16_bytes: b"BEEF".to_vec(),
            u32_bytes: b"ffffffff".to_vec(),
        },
        HexParams {
            nib: 5,
            byte: 0xfe,
            u16_val: 0x1ab,
            b0: 0x00,
            b1: 0xff,
            u16_bytes: b"0aB".to_vec(),
            u32_bytes: b"00aB12cD".to_vec(),
        },
        HexParams {
            nib: 14,
            byte: 0x01,
            u16_val: 0x0001,
            b0: b' ',
            b1: b'a',
            u16_bytes: b"0000".to_vec(),
            u32_bytes: b"00000000".to_vec(),
        },
    ];

    let hex_alphabet = b"0123456789abcdefABCDEF";
    let bad_chars: [u8; 10] = [b'g', b'G', b'/', b':', b'@', b'`', b'-', b' ', 0x00, 0xff];

    for (idx, p) in boundary.iter().enumerate() {
        out.push(eval_hex_case(format!("hex_{idx:03}"), p)?);
    }

    for idx in out.len()..100 {
        let nib = if rng.range_u64(4) == 0 {
            16u8.saturating_add(rng.next_u8() % 240)
        } else {
            rng.next_u8() % 16
        };
        let byte = rng.next_u8();
        let u16_val = match rng.range_u64(5) {
            0 => rng.next_u16() % 16,
            1 => rng.next_u16() % 256,
            2 => rng.next_u16() % 4096,
            _ => rng.next_u16(),
        };
        let pick_char = |rng: &mut Rng| -> u8 {
            if rng.range_u64(4) == 0 {
                rng.pick(&bad_chars).copied().unwrap_or(b'g')
            } else {
                rng.pick(hex_alphabet).copied().unwrap_or(b'0')
            }
        };
        let b0 = pick_char(rng);
        let b1 = pick_char(rng);

        let gen_hex_vec = |rng: &mut Rng, max_len: usize| -> Vec<u8> {
            let len = rng.range_usize(max_len.saturating_add(2));
            let mut v = Vec::with_capacity(len);
            let poison = rng.range_u64(4) == 0;
            let poison_pos = if len > 0 { rng.range_usize(len) } else { 0 };
            for pos in 0..len {
                if poison && pos == poison_pos {
                    v.push(rng.pick(&bad_chars).copied().unwrap_or(b'z'));
                } else {
                    v.push(rng.pick(hex_alphabet).copied().unwrap_or(b'0'));
                }
            }
            v
        };
        let p = HexParams {
            nib,
            byte,
            u16_val,
            b0,
            b1,
            u16_bytes: gen_hex_vec(rng, 4),
            u32_bytes: gen_hex_vec(rng, 8),
        };
        out.push(eval_hex_case(format!("hex_{idx:03}"), &p)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 2: Status, Priority, MessageType, Encoding (`Status`/`Prelude`/`Registry`) — 100 vectors
// ---------------------------------------------------------------------------

struct StatusParams {
    raw_code: i32,
    prio_raw: i32,
    opt_prio_rank: Option<u8>,
    kind_raw: i32,
    enc_u32: u32,
}

fn eval_status_case(id: String, p: &StatusParams) -> Result<DrtCase, String> {
    let opt_prio_in = match p.opt_prio_rank {
        None => "-".to_owned(),
        Some(r) => r.to_string(),
    };
    let input = format!(
        "status {id} {} {} {opt_prio_in} {} {}",
        p.raw_code, p.prio_raw, p.kind_raw, p.enc_u32
    );

    let sc = UStatusCode::from_raw(p.raw_code);
    let st = UStatus::from_raw(p.raw_code, None);
    if st.is_ok() != sc.is_ok() || st.canonical_code() != sc.canonical_code() {
        return Err(format!("status {id}: UStatus vs UStatusCode disagreement"));
    }

    let st_ok = b_str(sc.is_ok());
    let ucode_str = match sc.canonical_code() {
        None => "none".to_owned(),
        Some(c) => format!("{}:{}", c.to_i32(), b_str(UStatusCode::from_code(c) == sc)),
    };
    let ref_str = match sc.refusal_code() {
        None => "none".to_owned(),
        Some(r) => r.code().to_i32().to_string(),
    };
    let nz_str = match NonZeroStatusCode::from_raw(p.raw_code) {
        None => "none".to_owned(),
        Some(nz) => nz.raw_code().to_string(),
    };

    let prio_res = UPriority::from_i32(p.prio_raw);
    let p_dom = b_str(prio_res.is_ok());
    let p_rpc = b_str(matches!(prio_res, Ok(Some(pr)) if pr.is_rpc_eligible()));
    let p_eff = UPriority::effective_i32(p.prio_raw);

    let opt_p = p.opt_prio_rank.and_then(prio_from_rank);
    let p_orig = UPriority::originate(opt_p).to_i32();
    let p_guide = match opt_p {
        None => "na".to_owned(),
        Some(pr) => format!("1:{}", b_str(pr.is_rpc_eligible())),
    };

    let k_str = match UMessageType::from_i32(p.kind_raw) {
        Err(_) => "none".to_owned(),
        Ok(None) => "0:none".to_owned(),
        Ok(Some(k)) => format!("{}:{}", k.to_i32(), k.as_cloud_event_str()),
    };

    let enc_str = match EncodingId::from_u32(p.enc_u32) {
        Err(_) => "none".to_owned(),
        Ok(eid) => format!("{}:{}", eid.0, encoding_class_str(eid.class())),
    };

    let rust_verdict = format!(
        "status {id} {st_ok} {ucode_str} {ref_str} {nz_str} {p_dom} {p_rpc} {p_eff} {p_orig} {p_guide} {k_str} {enc_str}"
    );
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_status_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(100);
    let interesting_codes: [i32; 23] = [
        i32::MIN,
        -100,
        -1,
        0,
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        9,
        10,
        11,
        12,
        13,
        14,
        15,
        16,
        17,
        42,
        i32::MAX,
    ];
    let interesting_prios: [i32; 12] = [i32::MIN, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, i32::MAX];
    let interesting_kinds: [i32; 8] = [i32::MIN, -1, 0, 1, 2, 3, 4, 5];
    let interesting_encs: [u32; 13] = [
        0,
        1,
        7,
        8,
        0xDFFF,
        0xE000,
        0xEFFF,
        0xF000,
        0xF001,
        0xFFFE,
        0xFFFF,
        0x1_0000,
        u32::MAX,
    ];

    for (idx, &raw_code) in interesting_codes.iter().enumerate() {
        let prio_raw = interesting_prios
            .get(idx % interesting_prios.len())
            .copied()
            .unwrap_or(0);
        let opt_prio_rank = if idx % 8 == 0 {
            None
        } else {
            u8::try_from(idx % 8).ok()
        };
        let kind_raw = interesting_kinds
            .get(idx % interesting_kinds.len())
            .copied()
            .unwrap_or(0);
        let enc_u32 = interesting_encs
            .get(idx % interesting_encs.len())
            .copied()
            .unwrap_or(0);
        out.push(eval_status_case(
            format!("status_{idx:03}"),
            &StatusParams {
                raw_code,
                prio_raw,
                opt_prio_rank,
                kind_raw,
                enc_u32,
            },
        )?);
    }

    for idx in out.len()..100 {
        let raw_code = match rng.range_u64(3) {
            0 => rng.pick(&interesting_codes).copied().unwrap_or(0),
            1 => i32::try_from(rng.range_u64(20)).unwrap_or(0) - 2,
            _ => rng.next_i32(),
        };
        let prio_raw = match rng.range_u64(3) {
            0 => rng.pick(&interesting_prios).copied().unwrap_or(0),
            1 => i32::try_from(rng.range_u64(12)).unwrap_or(0) - 2,
            _ => rng.next_i32(),
        };
        let opt_prio_rank = match rng.range_u64(8) {
            0 => None,
            n => u8::try_from(n).ok(),
        };
        let kind_raw = if rng.range_u64(3) == 0 {
            rng.next_i32()
        } else {
            rng.pick(&interesting_kinds).copied().unwrap_or(1)
        };
        let enc_u32 = match rng.range_u64(3) {
            0 => rng.pick(&interesting_encs).copied().unwrap_or(0),
            1 => u32::from(rng.next_u16()),
            _ => rng.next_u32(),
        };
        out.push(eval_status_case(
            format!("status_{idx:03}"),
            &StatusParams {
                raw_code,
                prio_raw,
                opt_prio_rank,
                kind_raw,
                enc_u32,
            },
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 3: UUID (`UPProtocol.Spec.Basics.UUID`) — 120 vectors
// ---------------------------------------------------------------------------

struct UuidParams {
    msb1: u64,
    lsb1: u64,
    msb2: u64,
    lsb2: u64,
    parse_bytes: Vec<u8>,
    ttl_opt: Option<u32>,
    now_ms: u64,
}

fn eval_uuid_case(id: String, p: &UuidParams) -> Result<DrtCase, String> {
    let input = format!(
        "uuid {id} {} {} {} {} {} {} {}",
        p.msb1,
        p.lsb1,
        p.msb2,
        p.lsb2,
        encode_hex_bytes(&p.parse_bytes),
        opt_u64_in(p.ttl_opt.map(u64::from)),
        p.now_ms
    );

    let u1 = UUID::from_words(p.msb1, p.lsb1);
    let u2 = UUID::from_words(p.msb2, p.lsb2);
    let hyph = u1.to_hyphenated();
    let txt = core::str::from_utf8(&hyph).map_err(|e| format!("uuid {id}: non-utf8 text: {e}"))?;
    let ord = match u1.cmp(&u2) {
        Ordering::Less => "lt",
        Ordering::Equal => "eq",
        Ordering::Greater => "gt",
    };

    let exp = u1.is_expired(p.ttl_opt, p.now_ms);
    let exp_typed = u1.is_expired_at(
        p.ttl_opt.and_then(TtlMs::new),
        EpochMs::from_millis(p.now_ms),
    );
    if exp != exp_typed {
        return Err(format!(
            "uuid {id}: is_expired ({exp}) != is_expired_at ({exp_typed})"
        ));
    }

    let p_any_res = UUID::parse_hyphenated(&p.parse_bytes);
    let p_v7_res = UUID::parse_uprotocol(&p.parse_bytes);

    if let Ok(arr) = <&[u8; 36]>::try_from(p.parse_bytes.as_slice()) {
        if UUID::parse_hyphenated_array(arr) != p_any_res {
            return Err(format!(
                "uuid {id}: parse_hyphenated_array != parse_hyphenated"
            ));
        }
        if UUID::parse_uprotocol_array(arr) != p_v7_res {
            return Err(format!(
                "uuid {id}: parse_uprotocol_array != parse_uprotocol"
            ));
        }
    }

    let p_any = match p_any_res {
        Err(_) => "none".to_owned(),
        Ok(u) => format!("{}:{}", u.msb(), u.lsb()),
    };
    let p_v7 = match p_v7_res {
        Err(_) => "none".to_owned(),
        Ok(u) => format!("{}:{}", u.msb(), u.lsb()),
    };

    let rust_verdict = format!(
        "uuid {id} {} {} {} {} {txt} {ord} {} {p_any} {p_v7}",
        u1.timestamp_ms(),
        u1.version(),
        u1.variant(),
        b_str(u1.is_uprotocol()),
        b_str(exp)
    );
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_uuid_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(120);
    let (v7_m, v7_l) = v7_words(1_000, 0x123, 0x0042_0000_0000_0001);
    let (v7_max_m, v7_max_l) = v7_words(UNIX_MS_LIMIT - 1, 0x0fff, ENTROPY_LIMIT - 1);

    let boundary: Vec<UuidParams> = vec![
        // Exact inclusive deadline (live: ts + ttl == now)
        UuidParams {
            msb1: v7_m,
            lsb1: v7_l,
            msb2: v7_m,
            lsb2: v7_l,
            parse_bytes: b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f".to_vec(),
            ttl_opt: Some(100),
            now_ms: 1_100,
        },
        // One millisecond past deadline (expired: ts + ttl < now)
        UuidParams {
            msb1: v7_m,
            lsb1: v7_l,
            msb2: v7_m,
            lsb2: v7_l.wrapping_add(1),
            parse_bytes: b"0190E4C3-1A2B-7C3D-BE4F-5A6B7C8D9E0F".to_vec(),
            ttl_opt: Some(100),
            now_ms: 1_101,
        },
        // Absent TTL never expires even at u64::MAX
        UuidParams {
            msb1: 0,
            lsb1: 0,
            msb2: 0,
            lsb2: 1,
            parse_bytes: b"00000000-0000-0000-0000-000000000000".to_vec(),
            ttl_opt: None,
            now_ms: u64::MAX,
        },
        // Zero TTL never expires even on non-v7 UUID
        UuidParams {
            msb1: 0,
            lsb1: 0,
            msb2: u64::MAX,
            lsb2: u64::MAX,
            parse_bytes: b"0190e4c3-1a2b-4c3d-8e4f-5a6b7c8d9e0f".to_vec(),
            ttl_opt: Some(0),
            now_ms: u64::MAX,
        },
        // Positive TTL on non-v7 UUID fails closed (expired even at now = 0)
        UuidParams {
            msb1: 0x0000_0000_03e8_4000,
            lsb1: 0x8000_0000_0000_0000,
            msb2: 0,
            lsb2: 0,
            parse_bytes: b"0190e4c3-1a2b-7c3d-ce4f-5a6b7c8d9e0f".to_vec(),
            ttl_opt: Some(1),
            now_ms: 0,
        },
        // Wrong variant (0b11) with v7 version nibble -> non-v7 -> fail-closed expired
        UuidParams {
            msb1: v7_m,
            lsb1: 0xc000_0000_0000_0000,
            msb2: v7_m,
            lsb2: v7_l,
            parse_bytes: b"{0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f}".to_vec(),
            ttl_opt: Some(500),
            now_ms: 500,
        },
        // Max 48-bit timestamp + max u32 TTL at exact boundary
        UuidParams {
            msb1: v7_max_m,
            lsb1: v7_max_l,
            msb2: v7_max_m,
            lsb2: v7_max_l - 1,
            parse_bytes: b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0".to_vec(),
            ttl_opt: Some(u32::MAX),
            now_ms: (UNIX_MS_LIMIT - 1) + u64::from(u32::MAX),
        },
        // Max 48-bit timestamp + max u32 TTL + 1 -> expired
        UuidParams {
            msb1: v7_max_m,
            lsb1: v7_max_l,
            msb2: u64::MAX,
            lsb2: u64::MAX,
            parse_bytes: b"0190e4c31-a2b-7c3d-8e4f-5a6b7c8d9e0f".to_vec(),
            ttl_opt: Some(u32::MAX),
            now_ms: (UNIX_MS_LIMIT - 1) + u64::from(u32::MAX) + 1,
        },
        // Invalid digit & invalid UTF-8 byte in parse input
        UuidParams {
            msb1: u64::MAX,
            lsb1: u64::MAX,
            msb2: u64::MAX,
            lsb2: u64::MAX,
            parse_bytes: b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0g".to_vec(),
            ttl_opt: Some(10),
            now_ms: 0,
        },
        UuidParams {
            msb1: v7_m,
            lsb1: v7_l,
            msb2: v7_m,
            lsb2: v7_l,
            parse_bytes: vec![
                b'0', b'1', b'9', b'0', b'e', b'4', b'c', b'3', b'-', b'1', b'a', b'2', b'b', b'-',
                b'7', b'c', b'3', b'd', b'-', b'8', b'e', b'4', b'f', b'-', b'5', b'a', b'6', b'b',
                b'7', b'c', b'8', b'd', b'9', b'e', b'0', 0xff,
            ],
            ttl_opt: Some(10),
            now_ms: 1_005,
        },
    ];

    for (idx, p) in boundary.iter().enumerate() {
        out.push(eval_uuid_case(format!("uuid_{idx:03}"), p)?);
    }

    for idx in out.len()..120 {
        let make_v7 = rng.range_u64(3) != 0;
        let (msb1, lsb1) = if make_v7 {
            v7_words(
                rng.next_u64() & (UNIX_MS_LIMIT - 1),
                rng.next_u16() & 0x0fff,
                rng.next_u64() & (ENTROPY_LIMIT - 1),
            )
        } else {
            (rng.next_u64(), rng.next_u64())
        };
        let (msb2, lsb2) = match rng.range_u64(4) {
            0 => (msb1, lsb1),
            1 => (msb1, rng.next_u64()),
            _ => (rng.next_u64(), rng.next_u64()),
        };

        let ts = msb1 >> 16;
        let ttl_opt = match rng.range_u64(5) {
            0 => None,
            1 => Some(0),
            2 => Some(1),
            3 => Some(u32::MAX),
            _ => Some(rng.next_u32()),
        };
        let ttl_u64 = u64::from(ttl_opt.unwrap_or(0));
        let deadline = ts.saturating_add(ttl_u64);
        let now_ms = match rng.range_u64(6) {
            0 => deadline.saturating_sub(1),
            1 => deadline,
            2 => deadline.saturating_add(1),
            3 => 0,
            4 => u64::MAX,
            _ => rng.next_u64(),
        };

        let parse_u = UUID::from_words(msb1, lsb1);
        let mut parse_bytes = parse_u.to_hyphenated().to_vec();
        match rng.range_u64(6) {
            0 => {}
            1 => {
                // Uppercase some hex letters
                for b in &mut parse_bytes {
                    if b.is_ascii_lowercase() && rng.next_bool() {
                        *b = b.to_ascii_uppercase();
                    }
                }
            }
            2 => {
                // Flip a hyphen to underscore
                if let Some(slot) = parse_bytes.get_mut(8) {
                    *slot = b'_';
                }
            }
            3 => {
                // Inject non-hex char
                if let Some(slot) = parse_bytes.get_mut(3) {
                    *slot = b'z';
                }
            }
            4 => {
                // Wrong length
                let _ = parse_bytes.pop();
            }
            _ => {
                // Extra hyphen inside hex group
                if let Some(slot) = parse_bytes.get_mut(10) {
                    *slot = b'-';
                }
            }
        }

        out.push(eval_uuid_case(
            format!("uuid_{idx:03}"),
            &UuidParams {
                msb1,
                lsb1,
                msb2,
                lsb2,
                parse_bytes,
                ttl_opt,
                now_ms,
            },
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 4: Stateful UuidIssuer (`V7.pack`/`V7.next?`/`issue?`/`commit`) — 80 vectors
// ---------------------------------------------------------------------------

struct IssuerInit {
    ms: u64,
    cnt: u16,
    ent: u64,
    rev: u64,
}

struct IssuerParams {
    init: Option<IssuerInit>,
    steps: [(u64, u64, u64); 4],
}

fn eval_issuer_case(id: String, p: &IssuerParams) -> Result<DrtCase, String> {
    let (has_init, ims, icnt, ient, irev) = match &p.init {
        None => (0u8, 0u64, 0u16, 0u64, 0u64),
        Some(st) => (1u8, st.ms, st.cnt, st.ent, st.rev),
    };
    let input = format!(
        "issuer {id} {has_init} {ims} {icnt} {ient} {irev} {} {} {} {} {} {} {} {} {} {} {} {}",
        p.steps[0].0,
        p.steps[0].1,
        p.steps[0].2,
        p.steps[1].0,
        p.steps[1].1,
        p.steps[1].2,
        p.steps[2].0,
        p.steps[2].1,
        p.steps[2].2,
        p.steps[3].0,
        p.steps[3].1,
        p.steps[3].2,
    );

    let mut issuer = match &p.init {
        None => UuidIssuer::empty(),
        Some(st) => {
            let v7 = UuidV7State::new(st.ms, st.cnt, st.ent)
                .map_err(|e| format!("issuer {id}: invalid init state: {e}"))?;
            UuidIssuer::resume(v7, st.rev)
                .map_err(|e| format!("issuer {id}: resume failed: {e}"))?
        }
    };

    let mut prev_id = issuer.newest().map(UuidV7State::to_uuid);
    let mut step_out = Vec::with_capacity(4);
    for (rev, now, ent) in p.steps {
        let rev_before = issuer.revision();
        match issuer.issue(rev, now, ent) {
            Err(_) => {
                if issuer.revision() != rev_before {
                    return Err(format!("issuer {id}: failed issue mutated revision"));
                }
                step_out.push("none".to_owned());
            }
            Ok(issued) => {
                if !issued.is_uprotocol() {
                    return Err(format!("issuer {id}: issued non-v7 UUID"));
                }
                if let Some(prev) = prev_id
                    && !(prev < issued)
                {
                    return Err(format!("issuer {id}: non-monotonic issued UUID"));
                }
                prev_id = Some(issued);
                let hyph = issued.to_hyphenated();
                let txt = core::str::from_utf8(&hyph)
                    .map_err(|e| format!("issuer {id}: non-utf8 uuid: {e}"))?;
                step_out.push(format!("{txt}:{}", issuer.revision()));
            }
        }
    }

    let head_str = match issuer.newest() {
        None => "none".to_owned(),
        Some(st) => {
            let hyph = st.to_uuid().to_hyphenated();
            core::str::from_utf8(&hyph)
                .map_err(|e| format!("issuer {id}: non-utf8 head: {e}"))?
                .to_owned()
        }
    };

    let rust_verdict = format!(
        "issuer {id} {} {} {} {} {} {head_str}",
        step_out.first().map_or("", String::as_str),
        step_out.get(1).map_or("", String::as_str),
        step_out.get(2).map_or("", String::as_str),
        step_out.get(3).map_or("", String::as_str),
        issuer.revision()
    );
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_issuer_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(80);
    let boundary: Vec<IssuerParams> = vec![
        // Empty start: normal issue, same ms increment, rollback refused, later ms succeeds
        IssuerParams {
            init: None,
            steps: [(0, 1000, 7), (1, 1000, 9), (2, 999, 11), (2, 1001, 13)],
        },
        // Stale revision and out-of-range time/entropy leave history intact
        IssuerParams {
            init: None,
            steps: [
                (1, 1000, 0),
                (0, UNIX_MS_LIMIT, 0),
                (0, 1000, ENTROPY_LIMIT),
                (0, 1000, ENTROPY_LIMIT - 1),
            ],
        },
        // Resumed at counter 4094: 4095 succeeds, next same-ms exhausts, next ms resets counter
        IssuerParams {
            init: Some(IssuerInit {
                ms: 5000,
                cnt: 4094,
                ent: 42,
                rev: 3,
            }),
            steps: [(3, 5000, 1), (4, 5000, 2), (4, 4999, 3), (4, 5001, 4)],
        },
        // Max 48-bit timestamp at counter 4095: permanently exhausted at max timestamp
        IssuerParams {
            init: Some(IssuerInit {
                ms: UNIX_MS_LIMIT - 1,
                cnt: 4095,
                ent: 0,
                rev: 1,
            }),
            steps: [
                (1, UNIX_MS_LIMIT - 1, 0),
                (1, UNIX_MS_LIMIT, 0),
                (1, UNIX_MS_LIMIT - 2, 0),
                (0, UNIX_MS_LIMIT - 1, 0),
            ],
        },
    ];

    for (idx, p) in boundary.iter().enumerate() {
        out.push(eval_issuer_case(format!("issuer_{idx:03}"), p)?);
    }

    for idx in out.len()..80 {
        let init = if rng.next_bool() {
            let ms = match rng.range_u64(4) {
                0 => 0,
                1 => UNIX_MS_LIMIT - 2,
                _ => rng.next_u64() & 0x0000_0000_0fff_ffff,
            };
            let cnt = match rng.range_u64(4) {
                0 => 4094,
                1 => 4095,
                _ => rng.next_u16() & 0x0fff,
            };
            let ent = rng.next_u64() & (ENTROPY_LIMIT - 1);
            let rev = 1u64.saturating_add(rng.range_u64(5));
            Some(IssuerInit { ms, cnt, ent, rev })
        } else {
            None
        };

        let mut cur_rev = init.as_ref().map_or(0, |s| s.rev);
        let mut cur_ms = init.as_ref().map_or(1_000, |s| s.ms);
        let mut steps = [(0u64, 0u64, 0u64); 4];
        for slot in &mut steps {
            let rev = match rng.range_u64(5) {
                0 => cur_rev.saturating_sub(1),
                1 => cur_rev.saturating_add(1),
                _ => cur_rev,
            };
            let now = match rng.range_u64(6) {
                0 => cur_ms.saturating_sub(1),
                1 => cur_ms,
                2 => cur_ms.saturating_add(1),
                3 => UNIX_MS_LIMIT,
                _ => cur_ms.saturating_add(rng.range_u64(10)),
            };
            let ent = if rng.range_u64(8) == 0 {
                ENTROPY_LIMIT
            } else {
                rng.next_u64() & (ENTROPY_LIMIT - 1)
            };
            *slot = (rev, now, ent);
            if rev == cur_rev && now >= cur_ms && now < UNIX_MS_LIMIT && ent < ENTROPY_LIMIT {
                cur_rev = cur_rev.saturating_add(1);
                cur_ms = now;
            }
        }
        out.push(eval_issuer_case(
            format!("issuer_{idx:03}"),
            &IssuerParams { init, steps },
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 5: UUri Parse & Canonical Render (`UPProtocol.Spec.Basics.UUri`) — 100 vectors
// ---------------------------------------------------------------------------

fn eval_uuri_parse_case(id: String, raw: &[u8]) -> Result<DrtCase, String> {
    let input = format!("uuri_parse {id} {}", encode_hex_bytes(raw));
    let rust_verdict = match UUri::parse(raw) {
        Err(_) => format!("uuri_parse {id} err"),
        Ok(u) => {
            let canon = u
                .to_uri_text()
                .map_err(|e| format!("uuri_parse {id}: parsed UUri failed to_uri_text: {e}"))?;
            let conc = b_str(u.is_concrete());
            let rep = b_str(u.is_rpc_response());
            let meth = b_str(u.is_rpc_method());
            let top = b_str(u.is_event());
            format!(
                "uuri_parse {id} ok {} {} {} {} {conc} {rep} {meth} {top} {}",
                u.uentity_type_id(),
                u.uentity_instance_id(),
                u.uentity_major_version(),
                u.resource_id(),
                canon.as_str()
            )
        }
    };
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_uuri_parse_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(100);
    let max_128_host = "a".repeat(128);
    let over_129_host = "a".repeat(129);
    let max_128_uri = format!("up://{max_128_host}/FFFF/FFFF/FF/FFFF");
    let over_129_uri = format!("up://{over_129_host}/1/1/1/1");

    let curated: Vec<Vec<u8>> = vec![
        b"/0/1/0/0".to_vec(),
        b"/10a/2/1/8001".to_vec(),
        b"up:/00a/0001/01/8001".to_vec(),
        b"UP://host.example-1_~9/a/1/ff/0".to_vec(),
        b"Up://*/FFFF/FFFF/FF/FFFF".to_vec(),
        b"//192.0.2.1/1/1/1/1".to_vec(),
        b"//[::1]/1/1/1/8000".to_vec(),
        b"//[2001:db8::1]/1/1/1/7fff".to_vec(),
        b"//[2001:db8::192.0.2.1]/1/1/1/0".to_vec(),
        b"//[1:2:3:4:5:6:7:8]/1/1/1/fffe".to_vec(),
        b"//[::ffff:192.0.2.128]/1/1/1/1".to_vec(),
        b"//[1:2:3:4:5:6:192.0.2.1]/1/1/1/1".to_vec(),
        b"//[v1.abc:def]/1/1/1/1".to_vec(),
        b"//[Vf.A-Z_~!$&'()*+,;=:]/1/1/1/1".to_vec(),
        max_128_uri.into_bytes(),
        over_129_uri.into_bytes(),
        // Reject cases: zero instance, bad scheme, query, fragment, bad IPv6/IPvFuture/host
        b"/10a/0/1/8001".to_vec(),
        b"http://host/1/1/1/1".to_vec(),
        b"up:/a/1/1/0?q=1".to_vec(),
        b"up:/a/1/1/0#frag".to_vec(),
        b"///1/1/1/1".to_vec(),
        b"//Upper.Case/1/1/1/1".to_vec(),
        b"//a*b/1/1/1/1".to_vec(),
        b"//[::1::2]/1/1/1/1".to_vec(),
        b"//[1:2:3:4:5:6:7:8:9]/1/1/1/1".to_vec(),
        b"//[1:2:3:4:5:6:7::8]/1/1/1/1".to_vec(),
        b"//[::192.0.02.1]/1/1/1/1".to_vec(),
        b"//[::256.0.0.1]/1/1/1/1".to_vec(),
        b"//[::192.0.2.1::]/1/1/1/1".to_vec(),
        b"//[]/1/1/1/1".to_vec(),
        b"//[v.a]/1/1/1/1".to_vec(),
        b"//[v1.]/1/1/1/1".to_vec(),
        b"//[v1.bad space]/1/1/1/1".to_vec(),
        b"/10000/1/1/1".to_vec(),
        b"/1/1/100/1".to_vec(),
        b"/1/1/1".to_vec(),
        b"/1/1/1/1/1".to_vec(),
        b"".to_vec(),
        b"//host/1/1/1/".to_vec(),
        vec![
            b'/', b'/', 0xff, b'/', b'1', b'/', b'1', b'/', b'1', b'/', b'1',
        ],
    ];

    for (idx, raw) in curated.iter().enumerate() {
        out.push(eval_uuri_parse_case(format!("uuri_parse_{idx:03}"), raw)?);
    }

    let valid_hosts = [
        "",
        "*",
        "vcu-1",
        "sub.domain_0~x",
        "10.0.0.1",
        "[::1]",
        "[2001:db8:0:1::a]",
        "[::ffff:10.0.0.1]",
        "[v9.host:1]",
    ];
    let bad_hosts = [
        "BadHost",
        "host:80",
        "host space",
        "[::1::2]",
        "[1:2:3:4:5:6:7]",
        "[::1.2.3.04]",
        "[v1]",
        "a*b",
    ];
    let schemes = ["", "up:", "UP:", "uP:", "bad:"];

    for idx in out.len()..100 {
        let scheme = rng.pick(&schemes).copied().unwrap_or("up:");
        let use_bad_host = rng.range_u64(4) == 0;
        let host = if use_bad_host {
            rng.pick(&bad_hosts).copied().unwrap_or("BadHost")
        } else {
            rng.pick(&valid_hosts).copied().unwrap_or("vcu-1")
        };
        let t = match rng.range_u64(5) {
            0 => 0u16,
            1 => 0xFFFF,
            _ => rng.next_u16(),
        };
        let i = match rng.range_u64(5) {
            0 => 0u16,
            1 => 0xFFFF,
            _ => rng.next_u16().max(1),
        };
        let v = match rng.range_u64(4) {
            0 => 0u8,
            1 => 0xFF,
            _ => rng.next_u8(),
        };
        let r = match rng.range_u64(6) {
            0 => 0u16,
            1 => 1,
            2 => 0x7FFF,
            3 => 0x8000,
            4 => 0xFFFF,
            _ => rng.next_u16(),
        };
        let uri_str = if host.is_empty() {
            if rng.next_bool() {
                format!("{scheme}/{t:x}/{i:X}/{v:02x}/{r:04X}")
            } else {
                format!("{scheme}/{t:X}/{i:x}/{v:x}/{r:x}")
            }
        } else {
            format!("{scheme}//{host}/{t:x}/{i:X}/{v:x}/{r:X}")
        };
        let mut bytes = uri_str.into_bytes();
        if rng.range_u64(10) == 0 {
            bytes.extend_from_slice(b"?q");
        }
        out.push(eval_uuri_parse_case(
            format!("uuri_parse_{idx:03}"),
            &bytes,
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 6: UUri Raw/Checked Match & FromFields (`UUri.fromFields?`/`checkedMatch`) — 80 vectors
// ---------------------------------------------------------------------------

struct UuriFields {
    auth: Vec<u8>,
    t: u64,
    i: u64,
    v: u64,
    r: u64,
}

fn eval_uuri_match_case(id: String, p: &UuriFields, c: &UuriFields) -> Result<DrtCase, String> {
    let input = format!(
        "uuri_match {id} {} {} {} {} {} {} {} {} {} {}",
        encode_hex_bytes(&p.auth),
        p.t,
        p.i,
        p.v,
        p.r,
        encode_hex_bytes(&c.auth),
        c.t,
        c.i,
        c.v,
        c.r
    );

    let pa = AuthorityName::from_utf8_bytes(&p.auth)
        .map_err(|e| format!("uuri_match {id}: bad pattern auth: {e}"))?;
    let ca = AuthorityName::from_utf8_bytes(&c.auth)
        .map_err(|e| format!("uuri_match {id}: bad candidate auth: {e}"))?;
    let pu_res = UUri::try_from_fields(pa, p.t, p.i, p.v, p.r);
    let cu_res = UUri::try_from_fields(ca, c.t, c.i, c.v, c.r);

    let rust_verdict = match (pu_res, cu_res) {
        (Ok(pu), Ok(cu)) => {
            let pwf = b_str(pu.is_valid());
            let cwf = b_str(cu.is_valid());
            let raw = b_str(pu.matches(&cu));
            let chk = match pu.checked_match(&cu) {
                Err(_) => "err",
                Ok(b) => b_str(b),
            };
            let pcan = match pu.to_uri_text() {
                Err(_) => "none".to_owned(),
                Ok(s) => s.as_str().to_owned(),
            };
            let ccan = match cu.to_uri_text() {
                Err(_) => "none".to_owned(),
                Ok(s) => s.as_str().to_owned(),
            };
            format!("uuri_match {id} ok {pwf} {cwf} {raw} {chk} {pcan} {ccan}")
        }
        (pr, cr) => format!(
            "uuri_match {id} out_of_range {} {}",
            b_str(pr.is_ok()),
            b_str(cr.is_ok())
        ),
    };
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn gen_uuri_match_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(80);
    let boundary: Vec<(UuriFields, UuriFields)> = vec![
        // Wildcard matches local concrete
        (
            UuriFields {
                auth: b"*".to_vec(),
                t: 0xFFFF,
                i: 0xFFFF,
                v: 0xFF,
                r: 0xFFFF,
            },
            UuriFields {
                auth: b"".to_vec(),
                t: 0x10A,
                i: 2,
                v: 1,
                r: 0x8001,
            },
        ),
        // Concrete pattern does NOT match wildcard candidate (one-way matching)
        (
            UuriFields {
                auth: b"vcu-1".to_vec(),
                t: 0x10A,
                i: 2,
                v: 1,
                r: 0x8001,
            },
            UuriFields {
                auth: b"*".to_vec(),
                t: 0xFFFF,
                i: 0xFFFF,
                v: 0xFF,
                r: 0xFFFF,
            },
        ),
        // Zero instance candidate: raw matches, checked_match rejects
        (
            UuriFields {
                auth: b"*".to_vec(),
                t: 0xFFFF,
                i: 0xFFFF,
                v: 0xFF,
                r: 0xFFFF,
            },
            UuriFields {
                auth: b"".to_vec(),
                t: 1,
                i: 0,
                v: 1,
                r: 1,
            },
        ),
        // Non-ASCII UTF-8 authority ("café"): raw builds, wellFormed = false, checked_match = err
        (
            UuriFields {
                auth: "café".as_bytes().to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 1,
            },
            UuriFields {
                auth: "café".as_bytes().to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 1,
            },
        ),
        // Authority containing '/': invalid in wellFormed
        (
            UuriFields {
                auth: b"a/b".to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 1,
            },
            UuriFields {
                auth: b"a/b".to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 1,
            },
        ),
        // Out-of-range scalar fields
        (
            UuriFields {
                auth: b"".to_vec(),
                t: 65536,
                i: 1,
                v: 1,
                r: 1,
            },
            UuriFields {
                auth: b"".to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 1,
            },
        ),
        (
            UuriFields {
                auth: b"".to_vec(),
                t: 1,
                i: 1,
                v: 256,
                r: 1,
            },
            UuriFields {
                auth: b"".to_vec(),
                t: 1,
                i: 1,
                v: 1,
                r: 65536,
            },
        ),
    ];

    for (idx, (p, c)) in boundary.iter().enumerate() {
        out.push(eval_uuri_match_case(format!("uuri_match_{idx:03}"), p, c)?);
    }

    let auths: [&[u8]; 8] = [
        b"",
        b"*",
        b"vcu-1",
        b"vcu-2",
        b"[::1]",
        b"BadHost",
        b"a/b",
        "café".as_bytes(),
    ];

    for idx in out.len()..80 {
        let gen_one = |rng: &mut Rng| -> UuriFields {
            let auth = rng.pick(&auths).copied().unwrap_or(b"").to_vec();
            let t = match rng.range_u64(6) {
                0 => 0xFFFF,
                1 => 0x10A,
                2 => 0x10B,
                3 => 65536,
                _ => u64::from(rng.next_u16()),
            };
            let i = match rng.range_u64(6) {
                0 => 0xFFFF,
                1 => 0,
                2 => 1,
                3 => 2,
                _ => u64::from(rng.next_u16()),
            };
            let v = match rng.range_u64(5) {
                0 => 0xFF,
                1 => 1,
                2 => 2,
                3 => 256,
                _ => u64::from(rng.next_u8()),
            };
            let r = match rng.range_u64(5) {
                0 => 0xFFFF,
                1 => 0,
                2 => 0x8001,
                3 => 7,
                _ => u64::from(rng.next_u16()),
            };
            UuriFields { auth, t, i, v, r }
        };
        let p = gen_one(rng);
        let c = if rng.range_u64(3) == 0 {
            UuriFields {
                auth: if p.auth == b"*" {
                    b"vcu-1".to_vec()
                } else {
                    p.auth.clone()
                },
                t: if p.t == 0xFFFF { 0x10A } else { p.t },
                i: if p.i == 0xFFFF { 1 } else { p.i },
                v: if p.v == 0xFF { 1 } else { p.v },
                r: if p.r == 0xFFFF { 0x8001 } else { p.r },
            }
        } else {
            gen_one(rng)
        };
        out.push(eval_uuri_match_case(
            format!("uuri_match_{idx:03}"),
            &p,
            &c,
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Category 7: W3C Traceparent (`traceValueWithPolicy`/`traceValueOptional`) — 80 vectors
// ---------------------------------------------------------------------------

fn eval_trace_case(id: String, raw: &[u8]) -> DrtCase {
    let input = format!("trace {id} {}", encode_hex_bytes(raw));
    let kp = TraceRules::KnownPrefix.accepts(raw);
    let kp_opt = TraceRules::KnownPrefix.accepts_optional(raw);
    let ne = TraceRules::NonEmptyExtension.accepts(raw);
    let ne_opt = TraceRules::NonEmptyExtension.accepts_optional(raw);
    let rust_verdict = format!(
        "trace {id} {} {} {} {}",
        b_str(kp),
        b_str(kp_opt),
        b_str(ne),
        b_str(ne_opt)
    );
    DrtCase {
        id,
        input,
        rust_verdict,
    }
}

fn gen_trace_cases(rng: &mut Rng) -> Vec<DrtCase> {
    let mut out = Vec::with_capacity(80);
    let curated: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec(),
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-ext".to_vec(),
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01--".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-a-b-c".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01x".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-bad space".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-\x00".to_vec(),
        b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-\x7f".to_vec(),
        b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec(),
        b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-".to_vec(),
        b"00-00000000000000000000000000000000-00f067aa0ba902b7-01".to_vec(),
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01".to_vec(),
        b"00-4BF92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec(),
        b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0".to_vec(),
        b"00_4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec(),
        b"fe-00000000000000000000000000000001-0000000000000001-ff-!~".to_vec(),
    ];

    for (idx, raw) in curated.iter().enumerate() {
        out.push(eval_trace_case(format!("trace_{idx:03}"), raw));
    }

    let lower_hex = b"0123456789abcdef";
    for idx in out.len()..80 {
        let mut s = Vec::with_capacity(64);
        let ver = match rng.range_u64(5) {
            0 => *b"00",
            1 => *b"ff",
            2 => *b"01",
            _ => [
                rng.pick(lower_hex).copied().unwrap_or(b'0'),
                rng.pick(lower_hex).copied().unwrap_or(b'1'),
            ],
        };
        s.extend_from_slice(&ver);
        s.push(b'-');
        let zero_trace = rng.range_u64(10) == 0;
        for _ in 0..32 {
            s.push(if zero_trace {
                b'0'
            } else {
                rng.pick(lower_hex).copied().unwrap_or(b'1')
            });
        }
        s.push(b'-');
        let zero_parent = rng.range_u64(10) == 0;
        for _ in 0..16 {
            s.push(if zero_parent {
                b'0'
            } else {
                rng.pick(lower_hex).copied().unwrap_or(b'1')
            });
        }
        s.push(b'-');
        s.push(rng.pick(lower_hex).copied().unwrap_or(b'0'));
        s.push(rng.pick(lower_hex).copied().unwrap_or(b'1'));

        match rng.range_u64(7) {
            0 => {}
            1 => s.push(b'-'),
            2 => s.extend_from_slice(b"-ext:1~"),
            3 => s.extend_from_slice(b"--"),
            4 => s.push(b'x'),
            5 => s.extend_from_slice(b"-has space"),
            _ => {
                if let Some(slot) = s.get_mut(10) {
                    *slot = b'A';
                }
            }
        }
        out.push(eval_trace_case(format!("trace_{idx:03}"), &s));
    }
    out
}

// ---------------------------------------------------------------------------
// Category 8: UAttributes / UMessage / TTL Eligibility / BootDeadline Anchor — 140 vectors
// ---------------------------------------------------------------------------

struct RawUriSpec {
    auth: Vec<u8>,
    t: u16,
    i: u16,
    v: u8,
    r: u16,
}

impl RawUriSpec {
    fn to_uuri(&self) -> Result<UUri, String> {
        let a = AuthorityName::from_utf8_bytes(&self.auth)
            .map_err(|e| format!("bad UAttributes UUri authority: {e}"))?;
        Ok(UUri::from_packed_fields(
            a,
            EntityId::from_parts(self.t, self.i),
            self.v,
            self.r,
        ))
    }

    fn format_tokens(opt: Option<&Self>) -> String {
        match opt {
            None => "0 - 0 0 0 0".to_owned(),
            Some(u) => format!(
                "1 {} {} {} {} {}",
                encode_hex_bytes(&u.auth),
                u.t,
                u.i,
                u.v,
                u.r
            ),
        }
    }
}

struct AttrsParams {
    has_attrs: bool,
    kind_raw: i32,
    id: Option<(u64, u64)>,
    src: Option<RawUriSpec>,
    sink: Option<RawUriSpec>,
    prio: i32,
    ttl: u32,
    perm: Option<u32>,
    has_tok: bool,
    req_id: Option<(u64, u64)>,
    comm: Option<i32>,
    trace: Option<Vec<u8>>,
    enc: Option<u32>,
    has_payload: bool,
    now_ms: u64,
    boot_now: u64,
    skew: u64,
}

fn eval_attrs_case(id: String, p: &AttrsParams) -> Result<DrtCase, String> {
    let (has_id, id_msb, id_lsb) = match p.id {
        None => (0u8, 0u64, 0u64),
        Some((m, l)) => (1u8, m, l),
    };
    let (has_req, req_msb, req_lsb) = match p.req_id {
        None => (0u8, 0u64, 0u64),
        Some((m, l)) => (1u8, m, l),
    };
    let (has_trace, trace_tok) = match &p.trace {
        None => (0u8, "-".to_owned()),
        Some(bs) => (1u8, encode_hex_bytes(bs)),
    };

    let input = format!(
        "attrs {id} {} {} {has_id} {id_msb} {id_lsb} {} {} {} {} {} {} {has_req} {req_msb} {req_lsb} {} {has_trace} {trace_tok} {} {} {} {} {}",
        b_str(p.has_attrs),
        p.kind_raw,
        RawUriSpec::format_tokens(p.src.as_ref()),
        RawUriSpec::format_tokens(p.sink.as_ref()),
        p.prio,
        p.ttl,
        opt_u64_in(p.perm.map(u64::from)),
        b_str(p.has_tok),
        opt_i32_in(p.comm),
        opt_u64_in(p.enc.map(u64::from)),
        b_str(p.has_payload),
        p.now_ms,
        p.boot_now,
        p.skew,
    );

    let src_uuri = match &p.src {
        None => None,
        Some(s) => Some(s.to_uuri()?),
    };
    let sink_uuri = match &p.sink {
        None => None,
        Some(s) => Some(s.to_uuri()?),
    };
    let id_uuid = p.id.map(|(m, l)| UUID::from_words(m, l));
    let req_uuid = p.req_id.map(|(m, l)| UUID::from_words(m, l));

    let payload_opt: Option<&[u8]> = if p.has_payload { Some(&[0u8]) } else { None };

    let decoded_attrs: Option<UAttributesRef<'_>> = if !p.has_attrs {
        None
    } else {
        let kind_opt = UMessageType::from_i32(p.kind_raw).ok();
        let enc_res = match p.enc {
            None => Some(None),
            Some(raw_e) => EncodingId::from_u32(raw_e).ok().map(Some),
        };
        match (kind_opt, enc_res) {
            (Some(kind), Some(encoding)) => Some(UAttributesRef {
                kind,
                id: id_uuid,
                source: src_uuri.as_ref(),
                sink: sink_uuri.as_ref(),
                priority: p.prio,
                ttl: p.ttl,
                permission_level: p.perm,
                token: if p.has_tok { Some(b"tok") } else { None },
                request_id: req_uuid,
                commstatus: p.comm.map(UStatusCode::from_raw),
                traceparent: p.trace.as_deref(),
                encoding,
            }),
            _ => None,
        }
    };

    let dec_ok = decoded_attrs.is_some();
    let msg = UMessage {
        attributes: decoded_attrs.clone(),
        payload: payload_opt,
    };
    let cs_kp = msg.can_send_with(TraceRules::KnownPrefix);
    let cs_ne = msg.can_send_with(TraceRules::NonEmptyExtension);
    if cs_kp != msg.can_send() {
        return Err(format!(
            "attrs {id}: can_send != can_send_with(KnownPrefix)"
        ));
    }

    let exp_str: String = if !p.has_attrs {
        "na".to_owned()
    } else {
        // Construct header for TTL check even when kind/enc failed raw decode.
        let hdr_for_ttl = UAttributesRef {
            id: id_uuid,
            ttl: p.ttl,
            ..UAttributesRef::empty()
        };
        b_str(hdr_for_ttl.is_expired_at(EpochMs::from_millis(p.now_ms))).to_owned()
    };

    let anc_str: String = if !p.has_attrs {
        "na".to_owned()
    } else {
        match (id_uuid, TtlMs::new(p.ttl)) {
            (Some(u), Some(ttl_ms)) => match BootDeadline::anchor_wire_ttl(
                EpochMs::from_millis(u.timestamp_ms()),
                ttl_ms,
                EpochMs::from_millis(p.now_ms),
                BootMs::from_millis(p.boot_now),
                DurationMs::from_millis(p.skew),
            ) {
                None => "none".to_owned(),
                Some(dl) => dl.cutoff().as_millis().to_string(),
            },
            _ => "na".to_owned(),
        }
    };

    let rust_verdict = format!(
        "attrs {id} {} {} {} {exp_str} {anc_str}",
        b_str(dec_ok),
        b_str(cs_kp),
        b_str(cs_ne)
    );
    Ok(DrtCase {
        id,
        input,
        rust_verdict,
    })
}

fn topic_spec(auth: &[u8]) -> RawUriSpec {
    RawUriSpec {
        auth: auth.to_vec(),
        t: 0x10A,
        i: 1,
        v: 1,
        r: 0x8001,
    }
}

fn method_spec(auth: &[u8]) -> RawUriSpec {
    RawUriSpec {
        auth: auth.to_vec(),
        t: 0x10A,
        i: 1,
        v: 1,
        r: 7,
    }
}

fn reply_spec(auth: &[u8]) -> RawUriSpec {
    RawUriSpec {
        auth: auth.to_vec(),
        t: 0x10A,
        i: 1,
        v: 1,
        r: 0,
    }
}

fn auth_sink_spec(auth: &[u8]) -> RawUriSpec {
    RawUriSpec {
        auth: auth.to_vec(),
        t: 0xFFFF,
        i: 0xFFFF,
        v: 0xFF,
        r: 0xFFFF,
    }
}

fn gen_attrs_cases(rng: &mut Rng) -> Result<Vec<DrtCase>, String> {
    let mut out = Vec::with_capacity(140);
    let v7_a = v7_words(10_000, 1, 100);
    let v7_b = v7_words(10_050, 2, 200);
    let non_v7 = (0x0000_0000_2710_4000, 0x8000_0000_0000_0001);
    let tp_v00 = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec();
    let tp_v01_bare = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-".to_vec();
    let tp_v01_ext = b"01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-xyz".to_vec();
    let tp_bad = b"ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_vec();

    let curated: Vec<AttrsParams> = vec![
        // 0: Missing attributes
        AttrsParams {
            has_attrs: false,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 500,
            skew: 100,
        },
        // 1: Valid Publish with authority sink, payload + encoding, v00 traceparent
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: Some(auth_sink_spec(b"vcu-2")),
            prio: 2,
            ttl: 500,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: Some(tp_v00.clone()),
            enc: Some(1),
            has_payload: true,
            now_ms: 10_500,
            boot_now: 5000,
            skew: 100,
        },
        // 2: Publish with v01 bare trailing '-' traceparent (KnownPrefix=1, NonEmptyExtension=0)
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"")),
            sink: None,
            prio: 0,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: Some(tp_v01_bare.clone()),
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 0,
            skew: 0,
        },
        // 3: Publish with empty traceparent Some("") -> valid under both policies
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"")),
            sink: None,
            prio: 0,
            ttl: 100,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: Some(Vec::new()),
            enc: None,
            has_payload: false,
            now_ms: 10_101,
            boot_now: 500,
            skew: 0,
        },
        // 4: Valid Request (CS4, ttl > 0, explicit permission_level = Some(0), token present)
        AttrsParams {
            has_attrs: true,
            kind_raw: 2,
            id: Some(v7_a),
            src: Some(reply_spec(b"vcu-1")),
            sink: Some(method_spec(b"vcu-2")),
            prio: 5,
            ttl: 1_000,
            perm: Some(0),
            has_tok: true,
            req_id: None,
            comm: None,
            trace: Some(tp_v01_ext.clone()),
            enc: Some(0),
            has_payload: true,
            now_ms: 9_950,
            boot_now: 1_000,
            skew: 100,
        },
        // 5: Request with future skew exceeded -> valid header, anchor returns none
        AttrsParams {
            has_attrs: true,
            kind_raw: 2,
            id: Some(v7_a),
            src: Some(reply_spec(b"vcu-1")),
            sink: Some(method_spec(b"vcu-2")),
            prio: 6,
            ttl: 1_000,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 9_800,
            boot_now: 1_000,
            skew: 100,
        },
        // 6: Request with priority below CS4 (CS3 = 4) -> rejected
        AttrsParams {
            has_attrs: true,
            kind_raw: 2,
            id: Some(v7_a),
            src: Some(reply_spec(b"vcu-1")),
            sink: Some(method_spec(b"vcu-2")),
            prio: 4,
            ttl: 1_000,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 1_000,
            skew: 0,
        },
        // 7: Request with ttl = 0 -> rejected
        AttrsParams {
            has_attrs: true,
            kind_raw: 2,
            id: Some(v7_a),
            src: Some(reply_spec(b"vcu-1")),
            sink: Some(method_spec(b"vcu-2")),
            prio: 5,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 1_000,
            skew: 0,
        },
        // 8: Valid Response with unrecognized commstatus (-99) and boot_now overflow on anchor
        AttrsParams {
            has_attrs: true,
            kind_raw: 3,
            id: Some(v7_b),
            src: Some(method_spec(b"vcu-2")),
            sink: Some(reply_spec(b"vcu-1")),
            prio: 0,
            ttl: 200,
            perm: None,
            has_tok: false,
            req_id: Some(v7_a),
            comm: Some(-99),
            trace: None,
            enc: Some(0xFFFF),
            has_payload: true,
            now_ms: 10_050,
            boot_now: u64::MAX - 50,
            skew: 0,
        },
        // 9: Valid Notification
        AttrsParams {
            has_attrs: true,
            kind_raw: 4,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: Some(reply_spec(b"vcu-2")),
            prio: 7,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 0,
            skew: 0,
        },
        // 10: Unknown message kind (5) -> decode fails
        AttrsParams {
            has_attrs: true,
            kind_raw: 5,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 100,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 10_050,
            boot_now: 100,
            skew: 0,
        },
        // 11: Over-wide encoding (0x1_0000) -> decode fails
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 100,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: Some(0x1_0000),
            has_payload: true,
            now_ms: 10_050,
            boot_now: 100,
            skew: 0,
        },
        // 12: Missing ID with positive TTL -> fail-closed expired
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: None,
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 50,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 0,
            boot_now: 0,
            skew: 0,
        },
        // 13: Non-v7 ID with positive TTL -> fail-closed expired & invalid header
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(non_v7),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 50,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 0,
            boot_now: 0,
            skew: 0,
        },
        // 14: Invalid UTF-8 bytes in traceparent
        AttrsParams {
            has_attrs: true,
            kind_raw: 1,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: Some(vec![0xff, 0xfe]),
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 0,
            skew: 0,
        },
        // 15: Unspecified kind (0) -> decode succeeds, can_send = false
        AttrsParams {
            has_attrs: true,
            kind_raw: 0,
            id: Some(v7_a),
            src: Some(topic_spec(b"vcu-1")),
            sink: None,
            prio: 0,
            ttl: 0,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: Some(tp_bad.clone()),
            enc: None,
            has_payload: false,
            now_ms: 10_000,
            boot_now: 0,
            skew: 0,
        },
    ];

    for (idx, p) in curated.iter().enumerate() {
        out.push(eval_attrs_case(format!("attrs_{idx:03}"), p)?);
    }

    let trace_pool: [Option<Vec<u8>>; 6] = [
        None,
        Some(Vec::new()),
        Some(tp_v00),
        Some(tp_v01_bare),
        Some(tp_v01_ext),
        Some(tp_bad),
    ];

    for idx in out.len()..140 {
        let has_attrs = rng.range_u64(16) != 0;
        let kind_raw = match rng.range_u64(10) {
            0 => 0,
            1 => 5,
            2 | 3 => 1,
            4 | 5 => 2,
            6 | 7 => 3,
            _ => 4,
        };

        // Start from a role-consistent baseline for the chosen kind, then inject targeted mutations
        // so both valid and every kind of invalid header are well-covered.
        let ts = 1_000u64.saturating_add(rng.range_u64(100_000));
        let good_id = v7_words(ts, rng.next_u16() & 0x0fff, rng.next_u64());
        let id = match rng.range_u64(8) {
            0 => None,
            1 => Some(non_v7),
            _ => Some(good_id),
        };

        let (mut src, mut sink) = match kind_raw {
            1 => (
                Some(topic_spec(b"vcu-1")),
                if rng.next_bool() {
                    Some(auth_sink_spec(b"vcu-2"))
                } else {
                    None
                },
            ),
            2 => (Some(reply_spec(b"vcu-1")), Some(method_spec(b"vcu-2"))),
            3 => (Some(method_spec(b"vcu-2")), Some(reply_spec(b"vcu-1"))),
            _ => (Some(topic_spec(b"vcu-1")), Some(reply_spec(b"vcu-2"))),
        };

        // Occasional address/role perturbations
        match rng.range_u64(10) {
            0 => src = None,
            1 => sink = Some(topic_spec(b"vcu-2")),
            2 => {
                if let Some(s) = src.as_mut() {
                    s.i = 0;
                }
            }
            3 => {
                if let Some(s) = sink.as_mut() {
                    s.auth = b"*".to_vec();
                }
            }
            _ => {}
        }

        let prio = if kind_raw == 2 {
            match rng.range_u64(5) {
                0 => 4,
                1 => 8,
                _ => 5 + i32::try_from(rng.range_u64(3)).unwrap_or(0),
            }
        } else {
            match rng.range_u64(10) {
                0 => -1,
                1 => 8,
                _ => i32::try_from(rng.range_u64(8)).unwrap_or(0),
            }
        };

        let ttl = if kind_raw == 2 {
            match rng.range_u64(6) {
                0 => 0,
                1 => u32::MAX,
                _ => 100u32.saturating_add(rng.next_u32() % 5_000),
            }
        } else {
            match rng.range_u64(4) {
                0 => 0,
                1 => u32::MAX,
                _ => 1u32.saturating_add(rng.next_u32() % 2_000),
            }
        };

        let perm = if kind_raw == 2 && rng.next_bool() {
            Some(rng.next_u32() % 10)
        } else if rng.range_u64(12) == 0 {
            Some(0)
        } else {
            None
        };
        let has_tok = (kind_raw == 2 && rng.next_bool()) || rng.range_u64(12) == 0;
        let req_id = if kind_raw == 3 {
            match rng.range_u64(6) {
                0 => None,
                1 => Some(non_v7),
                _ => Some(v7_b),
            }
        } else if rng.range_u64(12) == 0 {
            Some(v7_b)
        } else {
            None
        };
        let comm = if kind_raw == 3 && rng.next_bool() {
            Some(if rng.next_bool() { 3 } else { -7 })
        } else if rng.range_u64(12) == 0 {
            Some(0)
        } else {
            None
        };

        let trace = rng.pick(&trace_pool).cloned().flatten();
        let has_payload = rng.next_bool();
        let enc = match rng.range_u64(8) {
            0 => Some(0x1_0000),
            1 => {
                // Intentionally mismatch payload presence
                if has_payload { None } else { Some(1) }
            }
            _ => {
                if has_payload {
                    Some(u32::from(rng.next_u16() % 8))
                } else {
                    None
                }
            }
        };

        let deadline = ts.saturating_add(u64::from(ttl));
        let now_ms = match rng.range_u64(6) {
            0 => ts.saturating_sub(50),
            1 => ts.saturating_sub(500),
            2 => deadline.saturating_sub(1),
            3 => deadline,
            4 => deadline.saturating_add(1),
            _ => ts.saturating_add(rng.range_u64(10_000)),
        };
        let boot_now = match rng.range_u64(5) {
            0 => u64::MAX - 10,
            1 => 0,
            _ => rng.range_u64(1_000_000),
        };
        let skew = match rng.range_u64(4) {
            0 => 0,
            1 => 100,
            2 => u64::MAX,
            _ => rng.range_u64(1_000),
        };

        out.push(eval_attrs_case(
            format!("attrs_{idx:03}"),
            &AttrsParams {
                has_attrs,
                kind_raw,
                id,
                src,
                sink,
                prio,
                ttl,
                perm,
                has_tok,
                req_id,
                comm,
                trace,
                enc,
                has_payload,
                now_ms,
                boot_now,
                skew,
            },
        )?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Corpus assembly, Lean oracle invocation, comparison & negative controls
// ---------------------------------------------------------------------------

/// Generate the full deterministic 800-vector DRT corpus and compute every Rust verdict.
///
/// # Errors
///
/// Returns an error if internal Rust self-consistency checks fail during generation.
pub fn generate_corpus(seed: u64) -> Result<Vec<DrtCase>, String> {
    let mut rng = Rng::new(seed);
    let mut cases = Vec::with_capacity(TOTAL_VECTORS);
    cases.extend(gen_hex_cases(&mut rng)?);
    cases.extend(gen_status_cases(&mut rng)?);
    cases.extend(gen_uuid_cases(&mut rng)?);
    cases.extend(gen_issuer_cases(&mut rng)?);
    cases.extend(gen_uuri_parse_cases(&mut rng)?);
    cases.extend(gen_uuri_match_cases(&mut rng)?);
    cases.extend(gen_trace_cases(&mut rng));
    cases.extend(gen_attrs_cases(&mut rng)?);
    if cases.len() != TOTAL_VECTORS {
        return Err(format!(
            "internal DRT corpus size mismatch: expected {TOTAL_VECTORS}, got {}",
            cases.len()
        ));
    }
    Ok(cases)
}

/// Invoke the compiled Lean 4 `up-core-drt` binary on `inputs`, returning one verdict line per input.
///
/// # Errors
///
/// Returns an error if the oracle binary fails to spawn, exits non-zero, or emits a line count
/// different from `inputs.len()`.
pub fn invoke_lean_oracle(oracle_bin: &Path, inputs: &[&str]) -> Result<Vec<String>, String> {
    let mut child = Command::new(oracle_bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn Lean oracle {}: {e}", oracle_bin.display()))?;

    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "failed to open Lean oracle stdin".to_owned())?;
        for line in inputs {
            writeln!(stdin, "{line}")
                .map_err(|e| format!("failed writing vector to Lean oracle stdin: {e}"))?;
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("failed waiting on Lean oracle: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Lean oracle {} exited with {}: {}",
            oracle_bin.display(),
            output.status,
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("Lean oracle emitted non-UTF-8 stdout: {e}"))?;
    let lines: Vec<String> = stdout
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() != inputs.len() {
        return Err(format!(
            "Lean oracle line count mismatch: sent {}, received {}",
            inputs.len(),
            lines.len()
        ));
    }
    Ok(lines)
}

/// Compare Rust verdicts against Lean verdicts line-for-line.
///
/// # Errors
///
/// Returns an error if `cases.len() != lean_verdicts.len()`.
pub fn compare_verdicts(cases: &[DrtCase], lean_verdicts: &[String]) -> Result<DrtReport, String> {
    if cases.len() != lean_verdicts.len() {
        return Err(format!(
            "verdict slice length mismatch: rust={}, lean={}",
            cases.len(),
            lean_verdicts.len()
        ));
    }
    let mut matched = 0usize;
    let mut divergences = Vec::new();
    for (index, (case, lean)) in cases.iter().zip(lean_verdicts.iter()).enumerate() {
        if case.rust_verdict == *lean {
            matched = matched.saturating_add(1);
        } else {
            divergences.push(Divergence {
                index,
                id: case.id.clone(),
                input: case.input.clone(),
                rust_verdict: case.rust_verdict.clone(),
                lean_verdict: lean.clone(),
            });
        }
    }
    Ok(DrtReport {
        total: cases.len(),
        matched,
        divergences,
    })
}

/// Negative-control self-check #1: mutate a single Rust verdict and verify `compare_verdicts`
/// catches the exact divergence instead of silently passing.
///
/// # Errors
///
/// Returns an error if the comparator fails to detect the injected mutation.
pub fn verify_comparator_negative_control(cases: &[DrtCase]) -> Result<(), String> {
    if cases.is_empty() {
        return Err("negative control requires non-empty corpus".to_owned());
    }
    let mut mutated: Vec<String> = cases.iter().map(|c| c.rust_verdict.clone()).collect();
    let target_idx = cases.len() / 2;
    let target_slot = mutated
        .get_mut(target_idx)
        .ok_or_else(|| "negative control target index out of bounds".to_owned())?;
    target_slot.push_str(" MUTATED_VERDICT");

    let report = compare_verdicts(cases, &mutated)?;
    if report.divergences.len() != 1 {
        return Err(format!(
            "comparator negative control expected 1 divergence, got {}",
            report.divergences.len()
        ));
    }
    let div = report
        .divergences
        .first()
        .ok_or_else(|| "missing divergence entry".to_owned())?;
    if div.index != target_idx {
        return Err(format!(
            "comparator negative control reported index {}, expected {target_idx}",
            div.index
        ));
    }
    Ok(())
}

/// Negative-control self-check #2: feed 5 deliberately perturbed adversarial inputs (covering
/// `Hex`, `Status`, `UUID`, `UUri`, and `UAttributes`/TTL) to the LIVE Lean oracle vs unperturbed
/// Rust evaluations and verify all 5 diverge (proving the Lean oracle actively computes real
/// specification verdicts rather than echoing or rubber-stamping).
///
/// # Errors
///
/// Returns an error if the live Lean oracle fails to diverge on any of the 5 perturbed probes.
pub fn verify_live_oracle_negative_controls(oracle_bin: &Path) -> Result<usize, String> {
    // 1. Hex: valid nibble 15 in Rust vs out-of-range nibble 16 in Lean.
    let valid_hex = eval_hex_case(
        "neg_hex".to_owned(),
        &HexParams {
            nib: 15,
            byte: 0xab,
            u16_val: 0x10,
            b0: b'f',
            b1: b'0',
            u16_bytes: b"1a".to_vec(),
            u32_bytes: b"1a2b".to_vec(),
        },
    )?;
    let bad_hex_in = "hex neg_hex 16 171 16 102 48 3161 31613262";

    // 2. Status: canonical code 3 (InvalidArgument) in Rust vs unrecognized code 42 in Lean.
    let valid_status = eval_status_case(
        "neg_status".to_owned(),
        &StatusParams {
            raw_code: UCode::InvalidArgument.to_i32(),
            prio_raw: 5,
            opt_prio_rank: Some(5),
            kind_raw: 2,
            enc_u32: 1,
        },
    )?;
    let bad_status_in = "status neg_status 42 5 5 2 1";

    // 3. UUID: live at exact inclusive deadline (1000 + 100 == 1100) in Rust vs expired (1101) in Lean.
    let (v7_m, v7_l) = v7_words(1_000, 0, 1);
    let valid_uuid = eval_uuid_case(
        "neg_uuid".to_owned(),
        &UuidParams {
            msb1: v7_m,
            lsb1: v7_l,
            msb2: v7_m,
            lsb2: v7_l,
            parse_bytes: b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f".to_vec(),
            ttl_opt: Some(100),
            now_ms: 1_100,
        },
    )?;
    let bad_uuid_in = format!(
        "uuid neg_uuid {v7_m} {v7_l} {v7_m} {v7_l} {} 100 1101",
        encode_hex_bytes(b"0190e4c3-1a2b-7c3d-8e4f-5a6b7c8d9e0f")
    );

    // 4. UUri: valid local address (/10a/1/1/8001) in Rust vs zero-instance (/10a/0/1/8001) in Lean.
    let valid_uuri = eval_uuri_parse_case("neg_uuri".to_owned(), b"/10a/1/1/8001")?;
    let bad_uuri_in = format!("uuri_parse neg_uuri {}", encode_hex_bytes(b"/10a/0/1/8001"));

    // 5. UAttributes: valid CS4 Request in Rust vs priority-below-RPC CS3 (4) Request in Lean.
    let valid_attrs = eval_attrs_case(
        "neg_attrs".to_owned(),
        &AttrsParams {
            has_attrs: true,
            kind_raw: 2,
            id: Some((v7_m, v7_l)),
            src: Some(reply_spec(b"vcu-1")),
            sink: Some(method_spec(b"vcu-2")),
            prio: 5,
            ttl: 500,
            perm: None,
            has_tok: false,
            req_id: None,
            comm: None,
            trace: None,
            enc: None,
            has_payload: false,
            now_ms: 1_200,
            boot_now: 500,
            skew: 0,
        },
    )?;
    let bad_attrs_in = format!(
        "attrs neg_attrs 1 2 1 {v7_m} {v7_l} {} {} 4 500 - 0 0 0 0 - 0 - - 0 1200 500 0",
        RawUriSpec::format_tokens(Some(&reply_spec(b"vcu-1"))),
        RawUriSpec::format_tokens(Some(&method_spec(b"vcu-2"))),
    );

    let rust_cases = [valid_hex, valid_status, valid_uuid, valid_uuri, valid_attrs];
    let perturbed_inputs = [
        bad_hex_in,
        bad_status_in,
        bad_uuid_in.as_str(),
        bad_uuri_in.as_str(),
        bad_attrs_in.as_str(),
    ];
    let lean_out = invoke_lean_oracle(oracle_bin, &perturbed_inputs)?;
    let report = compare_verdicts(&rust_cases, &lean_out)?;
    if report.divergences.len() != rust_cases.len() {
        return Err(format!(
            "live oracle negative control expected {}/{} divergences, got {}",
            rust_cases.len(),
            rust_cases.len(),
            report.divergences.len()
        ));
    }
    Ok(report.divergences.len())
}

/// Resolve the default path to the compiled Lean oracle binary (`proofs/.lake/build/bin/up-core-drt`).
#[must_use]
pub fn default_oracle_path() -> PathBuf {
    if let Ok(from_env) = std::env::var("UP_CORE_DRT_BIN") {
        let trimmed = from_env.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../proofs/.lake/build/bin/up-core-drt")
}

/// Run the full 800-vector Rust-vs-Lean DRT cross-check plus both negative-control self-checks.
///
/// # Errors
///
/// Returns a detailed diagnostic error on any divergence, oracle error, or failed negative control.
pub fn run_full_drt(oracle_bin: &Path, seed: u64) -> Result<(DrtReport, usize), String> {
    let corpus = generate_corpus(seed)?;
    verify_comparator_negative_control(&corpus)?;
    let inputs: Vec<&str> = corpus.iter().map(|c| c.input.as_str()).collect();
    let lean_verdicts = invoke_lean_oracle(oracle_bin, &inputs)?;
    let report = compare_verdicts(&corpus, &lean_verdicts)?;
    if !report.divergences.is_empty() {
        let mut msg = format!(
            "DRT FAILED: {}/{} vectors diverged against Lean oracle {}",
            report.divergences.len(),
            report.total,
            oracle_bin.display()
        );
        for d in report.divergences.iter().take(5) {
            let _ = write!(
                msg,
                "\n  [{}] id={}\n    input: {}\n    rust : {}\n    lean : {}",
                d.index, d.id, d.input, d.rust_verdict, d.lean_verdict
            );
        }
        return Err(msg);
    }
    let live_neg = verify_live_oracle_negative_controls(oracle_bin)?;
    Ok((report, live_neg))
}
