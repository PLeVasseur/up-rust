// SPDX-License-Identifier: Apache-2.0
//! G10 driver linked against the byte-identical `up_core` rlib built in scratch.
//! URI rows (`r*` ops) derive every address and text from integer arguments exactly as
//! `Oracle.lean` does; the `uri` section below mirrors `Oracle.Uri`. Message rows (`a*` ops) do the
//! same for headers and traceparents, and mirror `OracleAttributes`. Transport rows (`t*` ops) run a
//! script of slot operations on the loopback, and mirror `OracleTransport`.
#![forbid(unsafe_code)]

use std::cmp::Ordering;
use up_core::hex;
use up_core::{EncodingClass, EncodingId, EndpointError, MethodAddress, ReplyAddress, TopicAddress};
use up_core::{SendDecision, SendOutcomes, SendRefusal, TraceParent, TraceRules, UAttributes};
use up_core::{UAttributesError, UAttributesRef, UAttributesValidationError, UMessage, UMessageType, UPriority};
use up_core::{HexError, RefusalCode, UCode, UStatus, UStatusCode};
use up_core::{AuthorityName, EntityId, UUri, UUriError, UUriRef, UriTextBuf};
use up_core::{UuidError, UuidIssuer, UuidV7State, UUID};
use up_core::{deliver_copy, AdmissionPath, FrameMeta, Loopback, PayloadSizing, RouteDirection, RouteSetup};
use up_core::{RxCopy, RxLease, RxPoll, TransportOrigin, TxReservation, UStatusCode as Code, WireFormatId};
use up_core::{UTransportCore, UZeroCopyTransportCore as Core};

fn bytes(s: &str) -> Vec<u8> {
    if s == "-" || s == "_" {
        return vec![];
    }
    s.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn hex_of(bs: &[u8]) -> String {
    if bs.is_empty() {
        return "-".into();
    }
    bs.iter().map(|b| format!("{b:02x}")).collect()
}

fn flag(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

fn opt<T>(x: Option<T>, f: impl FnOnce(T) -> String) -> String {
    x.map_or_else(|| "none".into(), f)
}

fn err(e: HexError) -> &'static str {
    match e {
        HexError::InvalidDigit => "InvalidDigit",
        HexError::InvalidLength => "InvalidLength",
        HexError::NibbleOutOfRange => "NibbleOutOfRange",
        HexError::OutputTooSmall => "OutputTooSmall",
    }
}

fn message(s: &str) -> Option<String> {
    if s == "none" {
        None
    } else {
        Some(String::from_utf8(bytes(s)).unwrap())
    }
}

fn details(s: &str) -> Vec<Vec<u8>> {
    if s == "none" {
        vec![]
    } else {
        s.split(',').map(bytes).collect()
    }
}

fn describe(s: UStatus<'_>) -> String {
    let parts: Vec<String> = s.details().iter().map(|d| hex_of(d)).collect();
    let result = match s.into_result() {
        Ok(()) => "ok",
        Err(e) if e == s => "err",
        Err(_) => "err-mismatch",
    };
    format!(
        "{},{},{},{},{},{},{}",
        s.raw_code(),
        opt(s.canonical_code(), |c| c.to_i32().to_string()),
        flag(s.is_ok()),
        opt(s.message(), |m| hex_of(m.as_bytes())),
        s.details().len(),
        parts.join(";"),
        result
    )
}

/// Scenario tables shared with `lean/Oracle.lean` (same order, same hex). Vectors carry only
/// integers, so a status input is selected by index: messages (`none` = absent, `-` = present and
/// empty), detail lists (`none` = no details, `-` = one empty payload) and `code:message:details`.
const MESSAGES: [&str; 6] = ["none", "-", "6869", "c3a9e29c93f09f9a80", "446561646c696e65206578636565646564", "00"];
const DETAILS: [&str; 8] = ["none", "-", "00", "0102,ff", "ff,0102", "0102,fe", "-,-,-", "68656c6c6f,-,ff00ff,7f"];
const STATUSES: [&str; 19] = [
    "0:none:none",
    "0:-:none",
    "3:6869:none",
    "3:6869:0102,ff",
    "3:6869:ff,0102",
    "3:6869:0102,fe",
    "3:6869:0102",
    "3:6869:0102,ff,-",
    "-5:c3a9e29c93:-",
    "99:none:00,00,00",
    "3:6870:0102,ff",
    "4:6869:0102,ff",
    "3:none:0102,ff",
    "2147483647:-:6869,-,ff00ff",
    "-2147483648:none:-,-",
    "3:6869:0102,ff,0102,ff,0102,ff,0102,ff",
    "3:6869:0102,ff,0102,ff,0102,ff,0102,fe",
    "3:-:0102,ff",
    "-5:c3a9e29c93:00",
];

fn pick<'t>(table: &[&'t str], index: &str) -> &'t str {
    table[index.parse::<usize>().unwrap()]
}

fn parse_status(spec: &str) -> (i32, Option<String>, Vec<Vec<u8>>) {
    let parts: Vec<&str> = spec.split(':').collect();
    (parts[0].parse().unwrap(), message(parts[1]), details(parts[2]))
}

// ---- UUID (C5). Vectors carry integers only; both adapters derive the same inputs from them.

fn n64(s: &str) -> u64 {
    s.parse().unwrap()
}

fn uerr(e: UuidError) -> &'static str {
    match e {
        UuidError::InvalidLength => "InvalidLength",
        UuidError::MisplacedHyphen => "MisplacedHyphen",
        UuidError::InvalidDigit => "InvalidDigit",
        UuidError::WrongVersion => "WrongVersion",
        UuidError::WrongVariant => "WrongVariant",
        UuidError::OutOfRange => "OutOfRange",
        UuidError::StaleRevision => "StaleRevision",
        UuidError::ClockRollback => "ClockRollback",
        UuidError::CounterExhausted => "CounterExhausted",
    }
}

fn utext(id: UUID) -> String {
    String::from_utf8(id.to_hyphenated().to_vec()).unwrap()
}

fn uresult(r: Result<UUID, UuidError>) -> String {
    match r {
        Ok(id) => format!("ok,{},{}", id.msb(), id.lsb()),
        Err(e) => uerr(e).into(),
    }
}

fn ord(o: Ordering) -> &'static str {
    match o {
        Ordering::Less => "lt",
        Ordering::Equal => "eq",
        Ordering::Greater => "gt",
    }
}

fn state(s: &UuidV7State) -> String {
    format!("ok,{},{},{},{}", s.unix_ms(), s.counter(), s.entropy(), utext(s.to_uuid()))
}

/// Shape selector: 0 raw words, 1 version 7 + variant `10`, 2 version 7 + variant `11`,
/// 3 version 4 + variant `10`.
fn shape(m: u64, l: u64, s: u64) -> (u64, u64) {
    let version = |v: u64| (m & !0xf000) | (v << 12);
    let rfc = (l & !(3 << 62)) | (2 << 62);
    match s {
        0 => (m, l),
        1 => (version(7), rfc),
        2 => (version(7), l | (3 << 62)),
        _ => (version(4), rfc),
    }
}

/// Canonical lowercase 8-4-4-4-12 text, written here with `format!` (not by the crate).
fn canon(m: u64, l: u64) -> Vec<u8> {
    let h = format!("{m:016x}{l:016x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]).into_bytes()
}

/// Text mutation: 0 none, 1 ASCII uppercase, 2 set byte, 3 truncate, 4 insert byte, 5 delete,
/// 6 replace one byte by `é` (2 bytes), 7 replace two bytes by `é` (36 bytes, 35 characters).
fn mutate(mut t: Vec<u8>, kind: u64, pos: usize, byte: u8) -> Vec<u8> {
    match kind {
        0 => {}
        1 => t.make_ascii_uppercase(),
        2 => {
            if pos < t.len() {
                t[pos] = byte;
            }
        }
        3 => {
            if pos < t.len() {
                t.truncate(pos);
            }
        }
        4 => {
            if pos <= t.len() {
                t.insert(pos, byte);
            }
        }
        5 => {
            if pos < t.len() {
                t.remove(pos);
            }
        }
        6 => {
            if pos < t.len() {
                t.splice(pos..pos + 1, [0xc3, 0xa9]);
            }
        }
        _ => {
            if pos + 1 < t.len() {
                t.splice(pos..pos + 2, [0xc3, 0xa9]);
            }
        }
    }
    t
}

fn text_of(a: &[&str]) -> Vec<u8> {
    let (m, l) = shape(n64(a[0]), n64(a[1]), n64(a[2]));
    mutate(canon(m, l), n64(a[3]), n64(a[4]) as usize, n64(a[5]) as u8)
}

/// Four issuer steps from an empty or resumed issuer. Each step: revision selector (0 current,
/// 1 current + 1, 2 zero), clock selector (5: `2^48`, else newest ms + d - 2) and entropy.
fn issue_seq(a: &[u64]) -> String {
    let (start, sa, sb, sc, srev) = (a[0], a[1], a[2] as u16, a[3], a[4]);
    let mut issuer = if start == 0 {
        UuidIssuer::empty()
    } else {
        let newest = UuidV7State::new(sa, sb, sc).ok().unwrap();
        match UuidIssuer::resume(newest, srev) {
            Ok(i) => i,
            Err(e) => return format!("resume:{}", uerr(e)),
        }
    };
    let mut out = Vec::new();
    for k in 0..4 {
        let (rsel, d, e) = (a[5 + 3 * k], a[6 + 3 * k], a[7 + 3 * k]);
        let current = issuer.revision();
        let rev = match rsel {
            0 => current,
            1 => current.wrapping_add(1),
            _ => 0,
        };
        let base = issuer.newest().map_or(sa, UuidV7State::unix_ms);
        let now = if d == 5 { 1 << 48 } else { (base + d).saturating_sub(2) };
        match issuer.issue(rev, now, e) {
            Ok(id) => out.push(format!("ok:{}", utext(id))),
            Err(e) => out.push(uerr(e).into()),
        }
    }
    format!(
        "{}|rev={}|newest={}",
        out.join(";"),
        issuer.revision(),
        opt(issuer.newest(), |s| format!("{}:{}:{}", s.unix_ms(), s.counter(), s.entropy()))
    )
}

fn run_uuid(op: &str, a: &[&str]) -> String {
    match op {
        "uw" => {
            let (m, l) = shape(n64(a[0]), n64(a[1]), n64(a[2]));
            let id = UUID::from_words(m, l);
            let text = id.to_hyphenated();
            let bytes = id.to_be_bytes();
            let text_rt = UUID::parse_hyphenated(&text) == Ok(id);
            let bytes_rt = UUID::from_be_bytes(bytes) == id;
            let clone_eq = id.clone() == id;
            format!(
                "{},{},{},{},{},{},{},{},{},{},{},{}",
                id.timestamp_ms(),
                id.version(),
                id.variant(),
                flag(id.is_uprotocol()),
                id.as_u128(),
                utext(id),
                hex_of(&bytes),
                id.msb(),
                id.lsb(),
                flag(text_rt),
                flag(bytes_rt),
                flag(clone_eq)
            )
        }
        "ub" => {
            let mut raw = [0u8; 16];
            raw[..8].copy_from_slice(&n64(a[0]).to_be_bytes());
            raw[8..].copy_from_slice(&n64(a[1]).to_be_bytes());
            let id = UUID::from_be_bytes(raw);
            format!("{},{},{}", id.msb(), id.lsb(), id.as_u128())
        }
        "up" => uresult(UUID::parse_hyphenated(&text_of(a))),
        "uv" => uresult(UUID::parse_uprotocol(&text_of(a))),
        "us" => {
            let raw = text_of(a);
            let r = std::str::from_utf8(&raw).unwrap().parse::<UUID>();
            format!("{}|{}", uresult(r), flag(r.is_ok()))
        }
        "ue" => {
            let (m, l) = shape(n64(a[0]), n64(a[1]), n64(a[2]));
            let id = UUID::from_words(m, l);
            let ttl = n64(a[4]);
            let d = n64(a[5]);
            let now = if d == 5 { u64::MAX } else { ((m >> 16) + ttl + d).saturating_sub(2) };
            let ttl = if n64(a[3]) == 0 { None } else { Some(ttl as u32) };
            flag(id.is_expired(ttl, now)).into()
        }
        "uc" => {
            let (m1, l1) = (n64(a[0]), n64(a[1]));
            let (m2, l2) = match n64(a[4]) {
                0 => (n64(a[2]), n64(a[3])),
                1 => (m1, l1),
                2 => (m1, l1 ^ 1),
                _ => (m1 ^ 1, l1),
            };
            let x = UUID::from_words(m1, l1);
            let y = UUID::from_words(m2, l2);
            format!(
                "{},{},{},{},{},{},{},{},{}",
                ord(x.cmp(&y)),
                opt(x.partial_cmp(&y), |o| ord(o).into()),
                flag(x == y),
                flag(x != y),
                flag(x < y),
                flag(x <= y),
                flag(x > y),
                flag(x >= y),
                flag(x.max(y) == y)
            )
        }
        "vn" => match UuidV7State::new(n64(a[0]), n64(a[1]) as u16, n64(a[2])) {
            Ok(s) => state(&s),
            Err(e) => uerr(e).into(),
        },
        "vx" => {
            let x = n64(a[0]);
            let s = UuidV7State::new(x, n64(a[1]) as u16, n64(a[2])).ok().unwrap();
            let d = n64(a[3]);
            let now = if d == 5 { 1 << 48 } else { (x + d).saturating_sub(2) };
            match s.next(now, n64(a[4])) {
                Ok(t) => state(&t),
                Err(e) => uerr(e).into(),
            }
        }
        "vq" => {
            let (x, y, z, w) = (n64(a[0]), n64(a[1]) as u16, n64(a[2]), n64(a[3]));
            let s = UuidV7State::new(x, y, z).ok().unwrap();
            let t = UuidV7State::new(x ^ u64::from(w == 1), y ^ u16::from(w == 2), z ^ u64::from(w == 3))
                .ok()
                .unwrap();
            format!("{}{}", flag(s == t), flag(s != t))
        }
        "is" => issue_seq(&a.iter().map(|x| n64(x)).collect::<Vec<u64>>()),
        _ => "invalid-vector".into(),
    }
}

/// Coverage label of a UUID op, computed identically in `lean/Oracle.lean`.
fn uuid_branch(op: &str, a: &[&str], out: &str) -> String {
    let head = out.split(['|', ',', ':']).next().unwrap_or("");
    match op {
        "uw" => (if out.split(',').nth(3) == Some("1") { "v7" } else { "other" }).into(),
        "ub" => "value".into(),
        "ue" => (if out == "1" { "expired" } else { "live" }).into(),
        "uc" => head.into(),
        "vq" => (if out == "10" { "eq" } else { "ne" }).into(),
        "vx" => {
            if head == "ok" {
                (if out.split(',').nth(2) == Some("0") { "ok-later" } else { "ok-same" }).into()
            } else {
                head.into()
            }
        }
        "is" => {
            if out.starts_with("resume:") {
                return "resume-refused".into();
            }
            let first = out.split(['|', ';']).next().unwrap_or("");
            let tok = if first.starts_with("ok:") { "ok" } else { first };
            let v: Vec<u64> = a.iter().map(|x| n64(x)).collect();
            if v[0] == 1 && v[4] == u64::MAX && tok == "OutOfRange" && v[5] == 0 && v[6] != 5 && v[7] < 1 << 62 {
                "revision-boundary".into()
            } else {
                format!("{}-{}", if v[0] == 0 { "empty" } else { "resume" }, tok)
            }
        }
        _ => head.into(),
    }
}

const UUID_OPS: [&str; 11] = ["uw", "ub", "up", "uv", "us", "ue", "uc", "vn", "vx", "vq", "is"];

fn run(line: &str) -> String {
    let w: Vec<&str> = line.split(' ').collect();
    if let Some((op, args)) = w.split_first() {
        if UUID_OPS.contains(op) {
            return run_uuid(op, args);
        }
    }
    match w.as_slice() {
        ["ucode", n] => opt(UCode::from_i32(n.parse().unwrap()), |c| {
            let refusal = opt(RefusalCode::from_code(c), |r| r.code().to_i32().to_string());
            let open = UStatusCode::from_code(c);
            assert!(open == UStatusCode::from(c) && open.canonical_code() == Some(c));
            format!(
                "{},{},{},{},{}",
                c.to_i32(),
                flag(c.is_ok()),
                c.as_str(),
                refusal,
                open.raw_code()
            )
        }),
        ["scode", n] => {
            let s = UStatusCode::from_raw(n.parse().unwrap());
            format!(
                "{},{},{}",
                s.raw_code(),
                opt(s.canonical_code(), |c| c.to_i32().to_string()),
                flag(s.is_ok())
            )
        }
        ["refusal", n] => opt(UCode::from_i32(n.parse().unwrap()), |c| {
            opt(RefusalCode::from_code(c), |r| r.code().to_i32().to_string())
        }),
        ["scodemsg", n, m] => opt(UCode::from_i32(n.parse().unwrap()), |c| {
            let text = message(pick(&MESSAGES, m));
            match &text {
                None => describe(UStatus::from_code(c)),
                Some(t) => describe(UStatus::with_message(c, t)),
            }
        }),
        ["ssuccess"] => describe(UStatus::success()),
        ["sraw", n, m] => {
            let text = message(pick(&MESSAGES, m));
            describe(UStatus::from_raw(n.parse().unwrap(), text.as_deref()))
        }
        ["sdet", n, m, d] => {
            let text = message(pick(&MESSAGES, m));
            let owned = details(pick(&DETAILS, d));
            let borrowed: Vec<&[u8]> = owned.iter().map(Vec::as_slice).collect();
            let code = UStatusCode::from_raw(n.parse().unwrap());
            describe(UStatus::with_details(code, text.as_deref(), &borrowed))
        }
        ["seq", a, b] => {
            let (na, ma, da) = parse_status(pick(&STATUSES, a));
            let (nb, mb, db) = parse_status(pick(&STATUSES, b));
            let ba: Vec<&[u8]> = da.iter().map(Vec::as_slice).collect();
            let bb: Vec<&[u8]> = db.iter().map(Vec::as_slice).collect();
            let x = UStatus::with_details(UStatusCode::from_raw(na), ma.as_deref(), &ba);
            let y = UStatus::with_details(UStatusCode::from_raw(nb), mb.as_deref(), &bb);
            format!("{}{}", flag(x == y), flag(x != y))
        }
        ["nib", l, n] => {
            let n: u8 = n.parse().unwrap();
            let r = if *l == "1" {
                hex::encode_nibble_lower(n)
            } else {
                hex::encode_nibble_upper(n)
            };
            match r {
                Ok(d) => d.to_string(),
                Err(e) => err(e).into(),
            }
        }
        ["byte", l, n] => {
            let n: u8 = n.parse().unwrap();
            let r = if *l == "1" {
                hex::encode_byte_lower(n)
            } else {
                hex::encode_byte_upper(n)
            };
            String::from_utf8(r.to_vec()).unwrap()
        }
        ["dnib", n] => match hex::decode_nibble(n.parse().unwrap()) {
            Ok(v) => v.to_string(),
            Err(e) => err(e).into(),
        },
        ["dbyte", hi, lo] => match hex::decode_byte([hi.parse().unwrap(), lo.parse().unwrap()]) {
            Ok(v) => v.to_string(),
            Err(e) => err(e).into(),
        },
        ["u16", t] => match hex::decode_u16(&bytes(t)) {
            Ok(v) => v.to_string(),
            Err(e) => err(e).into(),
        },
        ["u32", t] => match hex::decode_u32(&bytes(t)) {
            Ok(v) => v.to_string(),
            Err(e) => err(e).into(),
        },
        ["short", n] => {
            let (buf, len) = hex::encode_u16_short_upper(n.parse().unwrap());
            assert!(buf[len..].iter().all(|&b| b == 0));
            format!("{} {}", len, String::from_utf8(buf[..len].to_vec()).unwrap())
        }
        ["enc", d, c] => {
            let data = bytes(d);
            let mut out = vec![b'?'; c.parse().unwrap()];
            match hex::encode_lower_into(&data, &mut out) {
                Ok(n) => format!("{} {}", n, hex_of(&out)),
                Err(e) => format!("{} {}", err(e), hex_of(&out)),
            }
        }
        ["dec", t, c] => {
            let text = bytes(t);
            let mut out = vec![0x55; c.parse().unwrap()];
            match hex::decode_into(&text, &mut out) {
                Ok(n) => format!("{} {}", n, hex_of(&out)),
                Err(e) => format!("{} {}", err(e), hex_of(&out)),
            }
        }
        _ => "invalid-vector".into(),
    }
}

const UVH_ERRORS: [&str; 5] = ["InvalidDigit", "InvalidLength", "NibbleOutOfRange", "OutputTooSmall", "none"];

/// Coverage label. Hex ops: the refusal or `value`. `ucode`: the enumerator name, so each of the 17
/// canonical codes is a required branch. Status carriers: `into_result` outcome and message class.
/// `seq`: `eq`, or the first input component that differs.
fn uvh_branch(op: &str, args: &[&str], out: &str) -> String {
    if UUID_OPS.contains(&op) {
        return uuid_branch(op, args, out);
    }
    let f: Vec<&str> = out.split(',').collect();
    if out == "none" {
        return "none".into();
    }
    match op {
        "ucode" => f[2].into(),
        "scode" => (if f[1] == "none" { "open" } else { "canonical" }).into(),
        "scodemsg" | "ssuccess" | "sraw" | "sdet" => {
            let class = match f[3] {
                "none" => "absent",
                "-" => "empty",
                _ => "text",
            };
            format!("{}-{}", f[6], class)
        }
        "seq" => {
            if out == "10" {
                return "eq".into();
            }
            if out != "01" {
                return "inconsistent".into();
            }
            let x = parse_status(pick(&STATUSES, args[0]));
            let y = parse_status(pick(&STATUSES, args[1]));
            (if x.0 != y.0 {
                "ne-code"
            } else if x.1.is_some() != y.1.is_some() {
                "ne-presence"
            } else if x.1 != y.1 {
                "ne-message"
            } else if x.2.len() != y.2.len() {
                "ne-dlen"
            } else {
                "ne-dbytes"
            })
            .into()
        }
        _ => {
            let head = out.split([',', ' ']).next().unwrap_or("");
            UVH_ERRORS.iter().find(|e| **e == head).copied().unwrap_or("value").into()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// uri (C6): shared input derivation, mirrored by `Oracle.Uri` in Oracle.lean.

const URI_OPS: [&str; 11] = ["rc", "ra", "rp", "rb", "rm", "rq", "rr", "rt", "re", "rx", "rf"];

/// Authority table; 13, 14 and 15 are `[0xff]`, 128 and 129 bytes of `a`; 45–60 use the bytes argument, 61–63 probe bracket limits.
const AUTHS: [&str; 45] = [
    "", "*", "vcu.my_vin", "vehicle-1", "192.168.1.1", "[2001:db8::7]", "[::1]", "[v1.x:y]",
    "[V1F.ab]", "VCU", "a b", "a/b", "\u{e9}.x", "", "", "", "[1:2:3:4:5:6:7:8]",
    "[1:2:3:4:5:6:7:8:9]", "[::ffff:192.168.1.1]", "[1::2::3]", "[v.x]", "[]", "*x", "1.2.3.256",
    "a~-._", "[2001:db8::]", "x", "[fe80::1%25en0]", "[1:2:3:4:5:6:192.168.1.1]",
    "[1:2:3:4:5:6:7:192.168.1.1]", "[V7.!$&'()*+,;=:]", "my_vin:1516", "2001:db8::7", "::",
    "1:2:3:4:5:6:7:8", "v1.a", "V1A.host:80!$&'()*+,;=", "0.0.0.0", "255.255.255.255", "01.2.3.4",
    "abcd", "12345", "::ffff:1.2.3.4", "1:2:3:4:5:6:7::8", ":::",
];
const SCHEMES: [&str; 8] = ["", "up:", "UP:", "uP:", "xy:", "up", "up::", "u:"];
const ALPHA: [u8; 29] = [
    b'/', b':', b'.', b'*', b'-', b'_', b'~', b'[', b']', b'v', b'V', b'x', b'X', b'a', b'A', b'f',
    b'F', b'0', b'9', b'g', b'G', b'?', b'#', b'@', b'%', b' ', 0xff, 0xc3, 0x00,
];

fn auth(sel: &str, rnd: &str) -> Vec<u8> {
    match n64(sel) {
        13 => vec![0xff],
        14 => vec![b'a'; 128],
        15 => vec![b'a'; 129],
        61 => [b"v1.".as_slice(), &[b'a'; 123]].concat(),
        62 => [b"v1.".as_slice(), &[b'a'; 124]].concat(),
        63 => [b"v1.".as_slice(), &[b'a'; 125]].concat(),
        s if s < 45 => AUTHS[s as usize].as_bytes().to_vec(),
        _ => bytes(rnd),
    }
}

fn uname(e: UUriError) -> &'static str {
    match e {
        UUriError::InvalidUtf8 => "InvalidUtf8",
        UUriError::AuthorityTooLong => "AuthorityTooLong",
        UUriError::InvalidAuthority => "InvalidAuthority",
        UUriError::FieldOutOfRange => "FieldOutOfRange",
        UUriError::ZeroInstanceId => "ZeroInstanceId",
        UUriError::InvalidSyntax => "InvalidSyntax",
        UUriError::TextTooLong => "TextTooLong",
    }
}

/// One hexadecimal segment: 0 minimal upper, 1 minimal lower, 2 zero-padded to `w`, 3 to `w + 1`.
fn segment(n: u64, w: usize, fmt: u64) -> String {
    match fmt {
        1 => format!("{n:x}"),
        2 => format!("{n:0w$X}"),
        3 => format!("{n:0x$X}", x = w + 1),
        _ => format!("{n:X}"),
    }
}

/// The URI text of an `rp` row: scheme, authority layout, four segments, then one mutation.
fn uri_text(a: &[&str]) -> Vec<u8> {
    let host = auth(a[1], a[2]);
    let mut t: Vec<u8> = SCHEMES[(n64(a[0]) % 8) as usize].as_bytes().to_vec();
    match n64(a[3]) % 4 {
        0 if host.is_empty() => t.push(b'/'),
        0 | 1 => {
            t.extend_from_slice(b"//");
            t.extend_from_slice(&host);
            t.push(b'/');
        }
        2 => {
            t.push(b'/');
            t.extend_from_slice(&host);
            t.push(b'/');
        }
        _ => t.push(b'/'),
    }
    let fmt = n64(a[8]) % 5;
    t.extend_from_slice(segment(n64(a[4]), 4, fmt).as_bytes());
    t.push(b'/');
    t.extend_from_slice(segment(n64(a[5]), 4, fmt).as_bytes());
    t.push(b'/');
    t.extend_from_slice(segment(n64(a[6]), 2, fmt).as_bytes());
    t.push(b'/');
    if fmt != 4 {
        t.extend_from_slice(segment(n64(a[7]), 4, fmt).as_bytes());
    }
    let pos = (n64(a[10]) % (t.len() as u64 + 1)) as usize;
    let byte = ALPHA[(n64(a[11]) % 29) as usize];
    match n64(a[9]) % 16 {
        1 if pos < t.len() => t[pos] = byte,
        2 if pos < t.len() => {
            t.remove(pos);
        }
        3 => t.insert(pos, byte),
        4 => t.truncate(pos),
        5 => t.push(b'/'),
        6 => t.push(byte),
        7 => t.make_ascii_uppercase(),
        _ => {}
    }
    t
}

/// `AuthorityName::from_utf8_bytes` then `UUri::try_from_fields`.
fn build(host: &[u8], t: u64, i: u64, v: u64, r: u64) -> Result<UUri, UUriError> {
    AuthorityName::from_utf8_bytes(host).and_then(|a| UUri::try_from_fields(a, t, i, v, r))
}

fn uri_fields(u: &UUri) -> String {
    let host = u.authority();
    format!(
        "{},{},{},{},{}",
        hex_of(host.as_bytes()),
        u.uentity_type_id(),
        u.uentity_instance_id(),
        u.uentity_major_version(),
        u.resource_id()
    )
}

fn mask(u: &UUri) -> String {
    [
        u.is_valid(),
        u.has_unnamed_authority(),
        u.has_wildcard_authority(),
        u.has_wildcard_entity_type(),
        u.has_wildcard_entity_instance(),
        u.has_wildcard_version(),
        u.has_wildcard_resource_id(),
        u.is_wildcard(),
        u.is_concrete(),
        u.is_rpc_method(),
        u.is_rpc_response(),
        u.is_event(),
        u.is_notification_destination(),
    ]
    .iter()
    .map(|&b| flag(b))
    .collect()
}

/// Pattern and candidate of an `rm`/`rq` row (flags: bits 0-4 pattern wildcards for authority,
/// type, instance, major, resource; bits 5-9 candidate field equal to the pattern's base value).
fn pair(a: &[&str]) -> Option<(UUri, UUri)> {
    let flags = n64(a[4]);
    let bit = |k: u32| flags >> k & 1 == 1;
    let base = auth(a[0], a[1]);
    let (t, i, v, r, d) = (n64(a[5]), n64(a[6]), n64(a[7]), n64(a[8]), n64(a[9]));
    let p = build(
        if bit(0) { b"*".as_slice() } else { base.as_slice() },
        if bit(1) { 0xFFFF } else { t },
        if bit(2) { 0xFFFF } else { i },
        if bit(3) { 0xFF } else { v },
        if bit(4) { 0xFFFF } else { r },
    );
    let c = build(
        &if bit(5) { base.clone() } else { auth(a[2], a[3]) },
        if bit(6) { t } else { (t + d) % 65536 },
        if bit(7) { i } else { (i + d) % 65536 },
        if bit(8) { v } else { (v + d) % 256 },
        if bit(9) { r } else { (r + d) % 65536 },
    );
    match (p, c) {
        (Ok(p), Ok(c)) => Some((p, c)),
        _ => None,
    }
}

fn text_buf_bytes(a: &[&str]) -> Vec<u8> {
    let (len, mode, pos) = (n64(a[0]) as usize, n64(a[1]) % 4, n64(a[2]) as usize);
    match mode {
        1 => {
            let mut b = vec![b'a'; len];
            if len > 0 {
                b[pos % len] = 0xff;
            }
            b
        }
        2 => "\u{e9}".repeat(len).into_bytes().into_iter().take(len).collect(),
        3 => vec![b'/'; len],
        _ => vec![b'a'; len],
    }
}

/// `(out, branch)` of one URI row.
fn run_uri(op: &str, a: &[&str]) -> (String, String) {
    let w = |s: &str| (s.to_string(), s.to_string());
    match op {
        // One-byte authority: `*` is the wildcard, every other valid one is a host character.
        "rc" => w(flag(AuthorityName::from_valid_bytes(&[n64(a[0]) as u8]).is_ok())),
        "ra" | "rf" => {
            let b = auth(a[0], a.get(1).copied().unwrap_or("-"));
            let from = match AuthorityName::from_utf8_bytes(&b) {
                Ok(x) => format!("ok:{}:{}:{}", flag(x.is_valid()), hex_of(x.as_bytes()), hex_of(x.as_str().as_bytes())),
                Err(e) => uname(e).into(),
            };
            let valid = AuthorityName::from_valid_bytes(&b);
            let named = valid.as_ref().map_or_else(|e| uname(*e).into(), |_| "ok".to_string());
            // `FromStr` agrees with the byte constructor on every text.
            let parsed = core::str::from_utf8(&b).map_or(true, |text| text.parse::<AuthorityName>() == valid);
            let h = valid.is_ok() && !b.is_empty();
            // The grammar of each literal is observed through its bracketed form.
            let inside = |pre: &[u8], post: &[u8]| {
                AuthorityName::from_valid_bytes(&[b"[".as_slice(), pre, &b, post, b"]"].concat()).is_ok()
            };
            let future = b.first().is_some_and(|c| c.eq_ignore_ascii_case(&b'v'));
            let (v6, fut) = (!future && inside(b"", b""), future && inside(b"", b""));
            let v4 = b.contains(&b'.') && inside(b"0:0:0:0:0:0:", b"");
            let h16 = !future && !b.contains(&b':') && inside(b"", b":0:0:0:0:0:0:0");
            let groups = inside(b"0:", b"");
            let utf8 = core::str::from_utf8(&b).is_ok();
            let out = format!(
                "{from},{named},{},{},{},{},{},{},{},{}",
                flag(h),
                flag(v4),
                flag(h16),
                flag(groups),
                flag(v6),
                flag(fut),
                flag(utf8),
                flag(parsed)
            );
            let branch = if !utf8 {
                "InvalidUtf8"
            } else if b.len() > 128 {
                "AuthorityTooLong"
            } else if b.is_empty() {
                "empty"
            } else if v6 {
                "ipv6"
            } else if fut {
                "ipvfuture"
            } else if h && b.first() == Some(&b'[') {
                "literal"
            } else if h {
                "name"
            } else {
                "invalid"
            };
            (out, branch.into())
        }
        "rp" => {
            let text = uri_text(a);
            let parsed = UUri::parse(&text);
            if core::str::from_utf8(&text).is_ok_and(|t| t.parse::<UUri>() != parsed) {
                return w("from-str-differs");
            }
            match parsed {
                Ok(u) => (format!("ok,{},{}", uri_fields(&u), hex_of(u.to_string().as_bytes())), "ok".into()),
                Err(e) => ("none".into(), uname(e).into()),
            }
        }
        "rb" => match build(&auth(a[0], a[1]), n64(a[2]), n64(a[3]), n64(a[4]), n64(a[5])) {
            Err(e) => w(uname(e)),
            Ok(u) => {
                let (txt, branch) = match u.to_uri_text() {
                    Ok(b) => (hex_of(b.as_str().as_bytes()), "ok"),
                    Err(e) => ("none".into(), uname(e)),
                };
                let reason = |r: Result<(), UUriError>| r.map_or_else(uname, |()| "ok");
                let rebuilt = UUri::new(
                    u.authority().clone(),
                    u.entity_id(),
                    u.uentity_major_version(),
                    u.resource_id(),
                );
                let out = format!(
                    "{txt},{},{},{},{},{},{}",
                    mask(&u),
                    u.uentity_id(),
                    hex_of(u.to_string().as_bytes()),
                    reason(u.validate()),
                    reason(UUriRef::from(&u).validate()),
                    reason(rebuilt.map(|v| assert!(v == u)))
                );
                (out, branch.into())
            }
        },
        "rm" => match pair(a) {
            None => w("badinput"),
            Some((p, c)) => {
                let checked = match p.checked_match(&c) {
                    Ok(true) => "T",
                    Ok(false) => "F",
                    Err(e) => uname(e),
                };
                let out = format!(
                    "{},{checked},{},{}",
                    flag(p.matches(&c)),
                    flag(p == c),
                    flag(p.authority() == c.authority())
                );
                (out, checked.into())
            }
        },
        "rq" => match pair(a) {
            None => w("badinput"),
            Some((p, c)) => (
                format!("{},{}", flag(p == c), flag(p.authority() == c.authority())),
                (if p == c { "eq" } else { "ne" }).into(),
            ),
        },
        "rr" => {
            let b = auth(a[0], a[1]);
            let entity = EntityId::from_parts(n64(a[2]) as u16, n64(a[3]) as u16);
            match UUriRef::try_from_parts(&b, entity, n64(a[4]) as u8, n64(a[5]) as u16) {
                Err(e) => w(uname(e)),
                Ok(view) => {
                    let owned = view.to_owned_uuri();
                    let back = owned.to_uri_ref();
                    let owned_bytes_eq_input = owned.authority_bytes() == b.as_slice();
                    let back_bytes_eq_input = back.authority_bytes() == b.as_slice();
                    let back_eq_view = back == view;
                    let from_back_eq_owned = UUri::from(back) == owned;
                    let entity_eq = owned.entity_id() == view.entity_id();
                    let out = format!(
                        "ok,{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                        flag(view.is_valid()),
                        flag(owned.is_valid()),
                        flag(owned_bytes_eq_input),
                        flag(back_bytes_eq_input),
                        flag(back_eq_view),
                        flag(from_back_eq_owned),
                        flag(entity_eq),
                        view.uentity_type_id(),
                        view.uentity_instance_id(),
                        view.uentity_major_version(),
                        view.resource_id(),
                        hex_of(view.authority_bytes()),
                        owned.uentity_type_id(),
                        owned.uentity_instance_id(),
                        owned.uentity_major_version(),
                        owned.resource_id(),
                        hex_of(owned.authority_bytes())
                    );
                    (out, (if view.is_valid() { "ok-valid" } else { "ok-invalid" }).into())
                }
            }
        }
        "rt" => {
            let b = text_buf_bytes(a);
            match UriTextBuf::from_bytes(&b) {
                Err(e) => w(uname(e)),
                Ok(t) => (
                    format!("ok,{},{},{}", t.len(), flag(t.is_empty()), hex_of(t.as_bytes())),
                    "ok".into(),
                ),
            }
        }
        "re" => match EntityId::try_from_u64_parts(n64(a[0]), n64(a[1])) {
            Err(e) => w(uname(e)),
            Ok(e) => (
                format!(
                    "ok,{},{},{},{},{},{}",
                    e.type_id(),
                    e.instance_id(),
                    e.as_u32(),
                    flag(e.is_valid()),
                    flag(e.has_wildcard_type()),
                    flag(e.has_wildcard_instance())
                ),
                (if e.is_valid() { "ok-valid" } else { "ok-zero" }).into(),
            ),
        },
        "rx" => {
            // Packed construction and the wildcard address: from_packed / from_packed_fields / any.
            let e = EntityId::from_packed(n64(a[0]) as u32);
            let u = UUri::from_packed_fields(AuthorityName::empty(), e, n64(a[1]) as u8, n64(a[2]) as u16);
            let any = UUri::any();
            let out = format!(
                "{},{},{},{},{}",
                uri_fields(&u),
                mask(&u),
                flag(any.matches(&u)),
                any.checked_match(&u).map_or_else(|e| uname(e).to_string(), |b| flag(b).to_string()),
                mask(&any)
            );
            (out, (if u.is_valid() { "valid" } else { "zero" }).into())
        }
        _ => w("invalid-op"),
    }
}

const ATTRIBUTE_OPS: [&str; 6] = ["ak", "at", "ao", "av", "ac", "aq"];
const TRACE: &[u8; 55] = b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
/// Replacement characters for a traceparent.
const MARKS: [u8; 10] = *b"-gA0f ~!\x7f1";

/// A traceparent text chosen by one number.
fn trace_text(v: u64) -> Vec<u8> {
    let w = v / 8;
    let mut t = TRACE.to_vec();
    match v % 8 {
        0 => t.clear(),
        2 => t[(w % 55) as usize] = MARKS[(w / 55 % 10) as usize],
        3 => t.truncate((w % 56) as usize),
        4 => {
            t[1] = b'1';
            t.push(b'-');
            t.extend((0..w % 80).map(|_| b'x'));
        }
        5 => {
            t[0] = b'f';
            t[1] = if w % 2 == 0 { b'f' } else { b'e' };
        }
        6 => t.extend_from_slice(if w % 2 == 0 { b"-x" } else { b"x" }),
        7 => {
            t[1] = b'1';
            t.extend_from_slice("-\u{e9}".as_bytes());
        }
        _ => {}
    }
    t
}

/// A UUID with the version and variant chosen by one number.
fn uuid_of(v: u64) -> UUID {
    UUID::from_words(0x0190_0000_0000_0abc | (v % 16) << 12, (v / 16 % 4) << 62 | v / 64)
}

/// An address of type `0xA`, chosen by one number.
fn address_of(v: u64) -> UUri {
    let pick = v % 45;
    let host = auth(&(if pick == 13 || pick == 15 { 26 } else { pick }).to_string(), "-");
    let resource = [0, 1, 7, 0x7fff, 0x8000, 0x8001, 0xfffe, 0xffff][(v / 45 % 8) as usize];
    let instance = [1, 1, 1, 0, 0xffff][(v / 360 % 5) as usize];
    let major = [1, 1, 1, 0xff][(v / 1800 % 4) as usize];
    build(&host, 0xa, instance, major, resource).unwrap()
}

/// The owned parts of a header.
#[derive(Clone)]
struct Parts {
    header: UAttributesRef<'static>,
    source: Option<UUri>,
    sink: Option<UUri>,
    token: Option<Vec<u8>>,
    trace: Option<Vec<u8>>,
}

impl Parts {
    fn view(&self) -> UAttributesRef<'_> {
        UAttributesRef {
            source: self.source.as_ref(),
            sink: self.sink.as_ref(),
            token: self.token.as_deref(),
            traceparent: self.trace.as_deref(),
            ..self.header.clone()
        }
    }
}

/// A valid header of type `kind`, or a Publish without a type for `0`.
fn template(kind: u64) -> Parts {
    let host = |resource: u64| Some(build(b"vcu.my_vin", 0xa, 1, 1, resource).unwrap());
    let mut header = UAttributesRef { id: Some(uuid_of(7 + 2 * 16)), ..UAttributesRef::empty() };
    header.kind = UMessageType::from_i32(kind as i32).unwrap();
    let (source, sink) = match kind {
        2 => (host(0), host(7)),
        3 => (host(7), host(0)),
        4 => (host(0x8001), host(0)),
        _ => (host(0x8001), None),
    };
    if kind == 2 {
        header.priority = 5;
        header.ttl = 1000;
    }
    if kind == 3 {
        header.request_id = Some(uuid_of(7 + 2 * 16 + 64));
    }
    Parts { header, source, sink, token: None, trace: None }
}

/// Change one field.
fn change(p: &mut Parts, what: u64, v: u64) {
    let status = UStatusCode::from_raw((v % 20) as i32 - 1);
    match what {
        8 => p.header.id = None,
        9 => p.header.id = Some(uuid_of(v)),
        10 => p.source = None,
        11 => p.source = Some(address_of(v)),
        12 => p.sink = None,
        13 => p.sink = Some(address_of(v)),
        14 => {
            let host = address_of(v).authority().clone();
            let entity = EntityId::from_parts(if v / 45 % 5 == 1 { 0xa } else { 0xffff }, if v / 45 % 5 == 2 { 1 } else { 0xffff });
            let major = if v / 45 % 5 == 3 { 1 } else { 0xff };
            p.sink = Some(UUri::from_packed_fields(host, entity, major, if v / 45 % 5 == 4 { 1 } else { 0xffff }));
        }
        15 => p.header.priority = (v % 12) as i32 - 2,
        16 => p.header.ttl = (v % 3) as u32,
        17 => p.header.permission_level = Some((v % 2) as u32),
        18 => p.token = Some(vec![b't'; (v % 80) as usize]),
        19 => p.header.request_id = None,
        20 => p.header.request_id = Some(uuid_of(v)),
        21 => p.header.commstatus = Some(status),
        22 => p.trace = Some(trace_text(v)),
        23 => std::mem::swap(&mut p.source, &mut p.sink),
        _ => {}
    }
}

fn endpoint_name(e: EndpointError) -> String {
    match e {
        EndpointError::Malformed(e) => uname(e).into(),
        other => format!("{other:?}"),
    }
}

/// `ok` or the reason, with the address detail in brackets.
fn reason(r: Result<(), UAttributesValidationError>) -> String {
    match r {
        Ok(()) => "ok".into(),
        Err(UAttributesValidationError::InvalidSource(e)) => format!("InvalidSource[{}]", endpoint_name(e)),
        Err(UAttributesValidationError::InvalidSink(e)) => format!("InvalidSink[{}]", endpoint_name(e)),
        Err(e) => format!("{e:?}"),
    }
}

fn decision(d: SendDecision<'_>, message: &UMessage<'_>) -> String {
    let code = d.code().to_i32();
    match d {
        SendDecision::Invalid(e) => format!("I:{code}:{}", reason(Err(e))),
        SendDecision::Earlier(r) => format!("E:{code}:{}", r.cause),
        SendDecision::OutOfRange => format!("O:{code}"),
        SendDecision::Runtime(r) => format!("R:{code}:{}", r.cause),
        SendDecision::Handed(m) => format!("H:{code}:{}", flag(std::ptr::eq(m, message))),
    }
}

/// The refusal numbered `n`, or none for `0` and above 16.
fn refusal_of(n: u64, cause: u64) -> Option<SendRefusal> {
    let code = UCode::from_i32(n as i32).and_then(RefusalCode::from_code)?;
    Some(SendRefusal { code, cause })
}

/// An ownership result and 25 independent comparisons. Refusals keep their column positions.
fn owned<const T: usize, const P: usize>(view: &UAttributesRef<'_>) -> String {
    let o = match UAttributes::<T, P>::from_ref(view) {
        Err(UAttributesError::TokenTooLong) => return format!("T{}", ",na".repeat(26)),
        Err(UAttributesError::TraceParentTooLong) => return format!("P{}", ",na".repeat(26)),
        Err(e) => panic!("unexpected materialization error {e:?}"),
        Ok(o) => o,
    };
    let mut out = vec!["O"];
    out.extend([o.kind() == view.kind,
        o.id() == view.id,
        o.source() == view.source,
        o.sink() == view.sink,
        o.priority() == view.priority,
        o.ttl() == view.ttl,
        o.permission_level() == view.permission_level,
        o.token() == view.token,
        o.request_id() == view.request_id,
        o.commstatus() == view.commstatus,
        o.traceparent() == view.traceparent,
        o.encoding() == view.encoding,
        o.as_attributes_ref() == *view].map(flag));
    out.push(flag(UAttributes::<T,P>::from_ref(view).is_ok_and(|fresh| fresh == o)));
    for p in [false,true] {
        out.push(flag(o.validate(p) == view.validate(p)));
        out.push(flag(o.is_valid(p) == view.is_valid(p)));
        for r in [TraceRules::KnownPrefix, TraceRules::NonEmptyExtension] {
            out.push(flag(o.validate_with(r,p) == view.validate_with(r,p)));
            out.push(flag(o.is_valid_with(r,p) == view.is_valid_with(r,p)));
        }
    }
    out.join(",")
}

fn header_fields(h: &UAttributesRef<'_>) -> String {
    let uri = |u: Option<&UUri>| u.map_or("-".into(), uri_fields);
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        h.kind.map_or(0, UMessageType::to_i32),
        opt(h.id, utext),
        uri(h.source),
        uri(h.sink),
        h.priority,
        h.ttl,
        opt(h.request_id, utext)
    )
}

/// `(out, branch)` of one message row.
fn run_attributes(op: &str, a: &[&str]) -> (String, String) {
    let n = |i: usize| n64(a[i]);
    match op {
        "ak" => {
            let raw: i32 = a[0].parse().unwrap();
            let kind = UMessageType::from_i32(raw);
            let class = UPriority::from_i32(raw);
            let wide = n(1) as u32;
            let encoding = EncodingId::from_u32(wide);
            let other = UPriority::from_i32((wide % 8) as i32).unwrap();
            let k = match kind {
                Ok(Some(k)) => format!("{}:{}", k.to_i32(), k.as_cloud_event_str()),
                Ok(None) => "0:-".into(),
                Err(_) => "none".into(),
            };
            let p = match class {
                Ok(c) => format!(
                    "{}:{}:{}:{}:{}",
                    c.map_or(0, UPriority::rank),
                    c.map_or(0, UPriority::to_i32),
                    flag(c.is_some_and(UPriority::is_rpc_eligible)),
                    UPriority::originate(c).to_i32(),
                    ord(c.cmp(&other))
                ),
                Err(_) => "none".into(),
            };
            let e = match encoding {
                Ok(e) => format!(
                    "{}:{}",
                    e.to_u32(),
                    match e.class() {
                        EncodingClass::Contract => "contract",
                        EncodingClass::Registry => "registry",
                        EncodingClass::Reserved => "reserved",
                        EncodingClass::PrivateUse => "private",
                    }
                ),
                Err(_) => "none".into(),
            };
            let branch = format!(
                "{}-{}",
                if kind.is_ok() { "kind" } else if class.is_ok() { "class" } else { "none" },
                e.rsplit(':').next().unwrap()
            );
            (format!("{k},{p},{e},{}", UPriority::effective_i32(raw)), branch)
        }
        "at" => {
            let t = trace_text(n(0));
            let (known, strict) = (TraceRules::KnownPrefix, TraceRules::NonEmptyExtension);
            let kept = TraceParent::<140>::from_bytes(&t).unwrap();
            let out = [known.accepts(&t),strict.accepts(&t),known.accepts_optional(&t),strict.accepts_optional(&t),
                kept.as_bytes() == t, kept.len() == t.len(), kept.is_empty() == t.is_empty(),
                kept.is_valid(known), kept.is_valid(strict)].map(flag).join(",");
            let branch = if t.is_empty() {
                "empty"
            } else if !known.accepts(&t) {
                "refused"
            } else if !strict.accepts(&t) {
                "bare-extension"
            } else if t.len() > 55 {
                "extension"
            } else {
                "plain"
            };
            (out, branch.into())
        }
        "ao" => {
            let text = |present: bool, len: u64| present.then(|| (0..len).map(|i| i as u8).collect::<Vec<u8>>());
            let (token, trace) = (text(n(2) % 2 == 0, n(0)), text(n(2) / 2 % 2 == 0, n(1)));
            let view = UAttributesRef { token: token.as_deref(), traceparent: trace.as_deref(), ..UAttributesRef::empty() };
            let out = [owned::<0, 0>(&view), owned::<1, 55>(&view), owned::<64, 128>(&view), owned::<2048, 300>(&view)].join(",");
            let branch = out.split(',').step_by(27).collect::<String>();
            (out, if branch.contains('T') && branch.contains('P') { "both" } else if branch.contains('T') { "token" } else if branch.contains('P') { "trace" } else { "fits" }.into())
        }
        "av" => {
            let mut p = template(n(0) % 5);
            change(&mut p, n(1), n(2));
            change(&mut p, n(3), n(4));
            let present = n(5) & 1 == 1;
            p.header.encoding = (present != (n(5) & 2 == 2)).then_some(EncodingId(n(4) as u16));
            let view = p.view();
            let rules = if n(6) == 1 { TraceRules::NonEmptyExtension } else { TraceRules::KnownPrefix };
            let checked = view.validate_with(rules, present);
            let message = UMessage { attributes: (n(5) & 4 == 0).then(|| view.clone()), payload: present.then_some(&[1, 2, 3][..]) };
            let outcomes = SendOutcomes { earlier: refusal_of(n(7), n(4)), is_in_domain: n(6) != 2, failure: refusal_of(n(8), n(2)) };
            let out = format!(
                "{},{},{},{},{},{},{},{},{},{},{}",
                reason(checked),reason(view.validate(present)),
                flag(view.is_valid_with(rules,present)),flag(view.is_valid(present)),
                reason(message.validate_with(rules)), reason(message.validate()),
                flag(message.can_send_with(rules)),flag(message.can_send()),
                decision(SendDecision::decide_with(rules, &message, outcomes), &message),
                decision(SendDecision::decide(&message, outcomes), &message),
                owned::<64, 128>(&view)
            );
            (out, format!("{}-{}", n(0) % 5, reason(checked)))
        }
        "ac" => {
            let (from, to) = (address_of(n(1)), address_of(n(2)));
            let (id, ttl) = (uuid_of(n(3)), n(4) as u32);
            let role = |u: &UUri| {
                let name = |r: Result<&UUri, EndpointError>| r.map_or_else(endpoint_name, |v| (if v == u { "ok" } else { "!" }).to_string());
                format!(
                    "{}/{}/{}",
                    name(TopicAddress::new(u).map(TopicAddress::uri)),
                    name(MethodAddress::new(u).map(MethodAddress::uri)),
                    name(ReplyAddress::new(u).map(ReplyAddress::uri))
                )
            };
            let request = UAttributesRef {
                kind: UMessageType::from_i32((n(5) % 5) as i32).unwrap(),
                id: Some(uuid_of(n(3) / 64)),
                source: Some(&from),
                sink: Some(&to),
                priority: 4 + (n(5) / 5 % 4) as i32,
                ttl,
                token: Some(b"t"),
                encoding: Some(EncodingId(3)),
                ..UAttributesRef::empty()
            };
            let built = match n(0) % 4 {
                0 => TopicAddress::new(&from).ok().map(|s| UAttributesRef::publish(id, s)),
                1 => TopicAddress::new(&from).ok().zip(ReplyAddress::new(&to).ok()).map(|(s, k)| UAttributesRef::notification(id, s, k)),
                2 => ReplyAddress::new(&from).ok().zip(MethodAddress::new(&to).ok()).map(|(s, k)| UAttributesRef::request(id, s, k, ttl)),
                _ => Some(UAttributesRef::response(id, &request)),
            };
            let (shown, branch) = match built {
                None => ("no-role".to_string(), "no-role".to_string()),
                Some(Ok(h)) => (header_fields(&h) + flag(h.is_valid(false)), "ok".into()),
                Some(Err(e)) => (reason(Err(e)), reason(Err(e))),
            };
            (format!("{},{},{shown}", role(&from), role(&to)), format!("{}-{branch}", n(0) % 4))
        }
        "aq" => {
            let side = |k: usize| {
                let mut p = template(n(0) % 5);
                change(&mut p, n(k), n(k + 1));
                p.header.encoding = (n(5) >> (k / 3) & 1 == 1).then_some(EncodingId((n(k + 1) % 2) as u16));
                p
            };
            let (l, r) = (side(1), side(3));
            let (x, y) = (l.view(), r.view());
            let own = |v: &UAttributesRef<'_>| UAttributes::<80, 140>::from_ref(v).unwrap();
            let (m, o) = (UMessage { attributes: Some(x.clone()), payload: Some(b"p") }, UMessage { attributes: Some(y.clone()), payload: Some(b"p") });
            let same = x == y;
            let out = [same, own(&x)==own(&y),m==o,y==x,x==x.clone(),m==m.clone()].map(flag).join(",");
            (out, (if same { "eq" } else { "ne" }).into())
        }
        _ => ("invalid-op".into(), "invalid-op".into()),
    }
}

// --- Transport rows --------------------------------------------------------

const TRANSPORT_OPS: [&str; 9] = ["tf", "ts", "th", "tx", "tr", "td", "tz", "te", "tg"];
/// The largest payload of the script's route.
const MTU: usize = 8;

type Frame = FrameMeta<0, 0>;

/// `0` is an absent payload, and `n + 1` one of `n` bytes.
fn optional(n: u64) -> Option<usize> {
    n.checked_sub(1).map(|len| len as usize)
}

fn script_frame(topic: &UUri, len: Option<usize>) -> Result<Frame, Code> {
    let header = UAttributesRef {
        kind: Some(UMessageType::Publish),
        id: Some(UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001)),
        source: Some(topic),
        encoding: len.map(|_| EncodingId(1)),
        ..UAttributesRef::empty()
    };
    FrameMeta::for_len(&header, len, WireFormatId(1))
}

fn shown_payload(payload: Option<&[u8]>) -> (String, &'static str) {
    match payload {
        None => ("absent".into(), "absent"),
        Some([]) => ("empty".into(), "empty"),
        Some(bytes) => (hex_of(bytes), "bytes"),
    }
}

/// A script over one route. Each step prints its outcome; the branch is that of the last step.
fn script<const SLOTS: usize>(fixed: bool, ending: u64, steps: &[u64]) -> (String, String) {
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let mut bus = Loopback::<SLOTS, MTU, 0, 0>::new(TransportOrigin(1));
    let sizing = if fixed { PayloadSizing::Fixed } else { PayloadSizing::Bounded };
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, MTU as u32);
    let first = script_frame(&topic, None).unwrap();
    let route = Core::prepare_loan_route(&mut bus, &first, setup.unwrap().with_sizing(sizing)).unwrap();
    let mut writers: Vec<(TxReservation, Option<usize>)> = Vec::new();
    let mut loans: Vec<RxLease> = Vec::new();
    let mut spent: Option<(u32, u64, u32)> = None;
    let (mut out, mut branch) = (Vec::new(), String::from("none"));
    let code = |c: Code| c.raw_code().to_string();
    for byte in steps.iter().flat_map(|word| word.to_be_bytes()) {
        let (op, arg) = (byte & 7, usize::from(byte >> 3));
        let (text, label) = match op {
            0 => {
                let len = optional(arg as u64 % 11);
                match Core::reserve_loan(&mut bus, route, &script_frame(&topic, len).unwrap()) {
                    Ok(tx) => {
                        let text = format!("{}.{}", tx.slot(), tx.generation());
                        writers.push((tx, len));
                        (text, "reserve-0".to_string())
                    }
                    Err(e) => (code(e), format!("reserve-{}", code(e))),
                }
            }
            1 if !writers.is_empty() => {
                let text = match bus.slot_mut(&writers[arg % writers.len()].0) {
                    Ok(slot) => {
                        for (i, to) in slot.iter_mut().enumerate() {
                            *to = (arg + 1 + i) as u8;
                        }
                        slot.len().to_string()
                    }
                    Err(e) => format!("!{}", code(e)),
                };
                (text, "write".into())
            }
            2 if !writers.is_empty() => {
                let (tx, len) = writers.remove(arg % 4 % writers.len());
                spent = Some((tx.slot(), tx.generation(), tx.capacity()));
                let written = match (arg / 4, len) {
                    (4, Some(n)) if n > 0 => Some(n - 1),
                    (5, Some(n)) => Some(n + 1),
                    (6, Some(_)) => None,
                    (7, _) => Some(0),
                    (_, len) => len,
                };
                let c = match Core::commit_loan(&mut bus, tx, written.map(|n| n as u32)) {
                    Ok(()) => "0".into(),
                    Err(e) => code(e.status()),
                };
                (c.clone(), format!("commit-{c}"))
            }
            3 if !writers.is_empty() => {
                let (tx, _) = writers.remove(arg % writers.len());
                spent = Some((tx.slot(), tx.generation(), tx.capacity()));
                let c = Core::abort_loan(&mut bus, tx).map_or_else(|e| code(e.status()), |()| "0".into());
                (c.clone(), format!("abort-{c}"))
            }
            4 => {
                let mark = Core::loan_drain_mark(&bus);
                match Core::try_receive_loan(&mut bus, route, mark) {
                    Ok(RxPoll::Frame(rx)) => {
                        let text = format!("{}.{}", rx.slot(), rx.generation());
                        loans.push(rx);
                        (text, "receive-frame".into())
                    }
                    Ok(RxPoll::Empty) => ("empty".into(), "receive-empty".into()),
                    Ok(RxPoll::WorkLimit) => ("limit".into(), "receive-limit".into()),
                    Err(e) => (code(e), format!("receive-{}", code(e))),
                }
            }
            5 if !loans.is_empty() => {
                let rx = &loans[arg % loans.len()];
                match (bus.view(rx), bus.lease_meta(rx)) {
                    (Ok(payload), Ok(meta)) => {
                        let agrees = meta.payload_len() == payload.map(|bytes| bytes.len() as u32);
                        let (text, label) = shown_payload(payload);
                        (if agrees { text } else { text + "/metadata-differs" }, format!("view-{label}"))
                    }
                    _ => ("refused".into(), "view-refused".into()),
                }
            }
            6 if !loans.is_empty() => {
                let rx = loans.remove(arg % loans.len());
                let c = bus.return_loan(rx).map_or_else(|e| code(e.status()), |()| "0".into());
                (c.clone(), format!("return-{c}"))
            }
            7 if arg == 31 => (bus.close_route(route).map_or_else(code, |()| "0".into()), "close".into()),
            7 => {
                // The last spent token again, and then a live one's numbers from another transport.
                let live = writers.first().map(|(tx, _)| (tx.slot(), tx.generation(), tx.capacity()));
                let Some(numbers) = live.or(spent) else { continue };
                let mut give_up = |origin, (slot, generation, capacity)| {
                    let token = TxReservation::issue(TransportOrigin(origin), slot, generation, capacity);
                    Core::abort_loan(&mut bus, token).map_or_else(|e| code(e.status()), |()| "0".into())
                };
                let again = spent.map_or("-".into(), |numbers| give_up(1, numbers));
                (again + &give_up(2, numbers), "stale".into())
            }
            _ => continue,
        };
        out.push(text);
        branch = label;
    }
    out.push(format!("free{}", bus.free_slots()));
    // Drain what is left through one of the three receiving interfaces.
    let mark = Core::loan_drain_mark(&bus);
    let mut meta = first;
    loop {
        let mut buffer = [0xEE; MTU];
        let copied = match ending {
            0 => deliver_copy(&mut bus, route, mark, &mut meta, &mut buffer).map_err(|error| match error {
                up_core::DeliveryError::Poll(e) => e,
                up_core::DeliveryError::Return(e) => e.status(),
                up_core::DeliveryError::Retained(e, loan) => {
                    bus.return_loan(loan).unwrap();
                    e
                }
            }),
            1 => UTransportCore::try_receive_classic(&mut bus, route, mark, &mut meta, &mut buffer),
            _ => match Core::try_receive_loan(&mut bus, route, mark) {
                Ok(RxPoll::Frame(rx)) => {
                    let payload = bus.view(&rx).unwrap();
                    let payload_len = payload.map(|bytes| bytes.len() as u32);
                    buffer[..payload.map_or(0, <[u8]>::len)].copy_from_slice(payload.unwrap_or(&[]));
                    bus.return_loan(rx).unwrap();
                    Ok(RxCopy::Frame { payload_len })
                }
                Ok(_) => Ok(RxCopy::Empty),
                Err(e) => Err(e),
            },
        };
        match copied {
            Ok(RxCopy::Frame { payload_len }) => {
                out.push(shown_payload(payload_len.map(|len| &buffer[..len as usize])).0);
            }
            Ok(_) => break,
            Err(e) => {
                out.push(code(e));
                break;
            }
        }
    }
    out.push(format!("free{}", bus.free_slots()));
    (out.join(";"), branch)
}

// basics/uattributes_uuid_validation.feature SHA-256 6c274bc222a204ffda8085b47744dab7779a67436b0af890cda86b66916c73a9
const HEADER_IDS: [&str; 19] = [
    "00000000-0001-0000-8000-0000000000ab",
    "00000000-0001-1000-8000-0000000000ab",
    "00000000-0001-2000-8000-0000000000ab",
    "00000000-0001-3000-8000-0000000000ab",
    "00000000-0001-4000-8000-0000000000ab",
    "00000000-0001-5000-8000-0000000000ab",
    "00000000-0001-6000-8000-0000000000ab",
    "00000000-0001-8000-8000-0000000000ab",
    "00000000-0001-9000-8000-0000000000ab",
    "00000000-0001-a000-8000-0000000000ab",
    "00000000-0001-b000-8000-0000000000ab",
    "00000000-0001-c000-8000-0000000000ab",
    "00000000-0001-d000-8000-0000000000ab",
    "00000000-0001-e000-8000-0000000000ab",
    "00000000-0001-f000-8000-0000000000ab",
    "00000000-0001-7000-0000-0000000000ab",
    "00000000-0001-7000-4000-0000000000ab",
    "00000000-0001-7000-c000-0000000000ab",
    "00000000-0001-7000-8000-0000000000ab",
];

fn transmit(i: usize, path: u64, presence: u64) -> (String, String) {
    use up_core::{Exposure, UOwnedTransportCore as Owned};
    // Earlier-slice parser mutations can invalidate these fixtures. Observe
    // that outcome in the same way as the specification runner.
    let Ok(id) = UUID::parse_hyphenated(HEADER_IDS[i].as_bytes()) else {
        return ("bad-uuid".into(), "error".into());
    };
    let Ok(control) = UUID::parse_uprotocol(HEADER_IDS[18].as_bytes()) else {
        return ("bad-control".into(), "error".into());
    };
    let payload = match presence {
        0 => None,
        1 => Some(&b""[..]),
        _ => Some(&b"A"[..]),
    };
    let len = payload.map(<[u8]>::len);
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let mut header = UAttributesRef::publish(
        control,
        TopicAddress::new(&topic).unwrap(),
    )
    .unwrap();
    header.encoding = len.map(|_| EncodingId(1));
    let good = Frame::describe(&header, payload, WireFormatId(1)).unwrap();
    header.id = Some(id);
    let first = reason(header.validate(payload.is_some()));
    let made = Frame::for_len(&header, len, WireFormatId(1));
    let structural = made.is_ok();
    let meta = made.unwrap();
    let mut bus = Loopback::<1, 8, 0, 0>::new(TransportOrigin(1));
    let setup = RouteSetup::new(
        AdmissionPath::DirectTrustedSealed,
        RouteDirection::Bidirectional,
        8,
        8,
    )
    .unwrap();
    let route = Core::prepare_loan_route(&mut bus, &good, setup).unwrap();
    let mut ticket =
        (path == 3).then(|| Owned::reserve_owned(&mut bus, route, len).unwrap());
    let before = bus.free_slots();
    let mark = Core::loan_drain_mark(&bus);
    let exp = |e| match e {
        Exposure::NotExposed => "N",
        Exposure::Uncertain => "U",
    };
    let result = match path {
        0 => UTransportCore::send(&mut bus, route, &meta, payload)
            .map_err(|r| (r.status(), exp(r.exposure()))),
        1 => up_core::publish_copy(&mut bus, route, &meta, payload)
            .map_err(|r| (r.status(), exp(r.exposure()))),
        2 => match Core::reserve_loan(&mut bus, route, &meta) {
            Err(e) => Err((e, "na")),
            Ok(tx) => {
                if let Some(p) = payload {
                    up_core::write_at(&mut bus, &tx, 0, p).unwrap();
                }
                Core::commit_loan(&mut bus, tx, meta.payload_len())
                    .map_err(|r| (r.status(), exp(r.exposure())))
            }
        },
        3 => Owned::handoff(&mut bus, ticket.take().unwrap(), &meta, payload).map_err(|r| {
            let error = (r.status(), exp(r.exposure()));
            ticket = r.into_reservation();
            error
        }),
        _ => unreachable!(),
    };
    let (status, exposure) = result.map_or_else(|(e, x)| (e.raw_code(), x), |()| (0, "na"));
    let kept = ticket.is_some();
    let credit = bus.free_slots();
    let same = mark == Core::loan_drain_mark(&bus);
    let drain = |bus: &mut Loopback<1, 8, 0, 0>, expected: &Frame| {
        let mark = Core::loan_drain_mark(bus);
        let mut count = 0;
        let mut exact = true;
        for _ in 0..=1 {
            match Core::try_receive_loan(bus, route, mark).unwrap() {
                RxPoll::Frame(rx) => {
                    exact &= bus.lease_meta(&rx) == Ok(expected);
                    exact &= bus.view(&rx) == Ok(payload);
                    bus.return_loan(rx).unwrap();
                    count += 1;
                }
                RxPoll::Empty => break,
                RxPoll::WorkLimit => panic!("unexpected work limit"),
            }
        }
        let _ = bus.service(1).unwrap();
        (count, exact)
    };
    // Occupancy counts every queued frame. The separate end-to-end matrix checks
    // the contents of initial deliveries. A retry succeeds only on an exact match.
    let (queued, _) = drain(&mut bus, &meta);
    let retry = if status == 0 {
        "na"
    } else {
        let sent = if path == 3 {
            ticket.is_some_and(|tx| Owned::handoff(&mut bus, tx, &good, payload).is_ok())
        } else {
            UTransportCore::send(&mut bus, route, &good, payload).is_ok()
        };
        flag(sent && drain(&mut bus, &good) == (1, true))
    };
    let kind = if id.version() != 7 {
        "version"
    } else if id.variant() != 2 {
        "variant"
    } else {
        "valid"
    };
    (
        format!(
            "1,{},{},{},{},{first},{status},{exposure},{},{before},{credit},{},{queued},{retry},{}",
            id.version(),
            id.variant(),
            flag(id.is_uprotocol()),
            flag(structural),
            flag(kept),
            flag(same),
            bus.free_slots()
        ),
        format!("{path}-{presence}-{kind}"),
    )
}

enum WriterOffer {
    Issued(u32),
    Grant,
}

/// Paths 1–4 pair a public reconstruction (tx) with the actual grant (tg).
/// Even exact public fields cannot confer custody. The independent local
/// capacity-only control is in src/lease.rs:753–766. Path 0 includes a live
/// read. Paths 5–7 use the grant to test header and presence changes.
fn checked_writer(path: u64, offer: WriterOffer) -> (String, String) {
    use up_core::{Exposure, UOwnedTransportCore};
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let reserved = match path { 6 => None, 7 => Some(0), _ => Some(8) };
    let original = script_frame(&topic, reserved).unwrap();
    let mut bus = Loopback::<1, 8, 0, 0>::new(TransportOrigin(1));
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 8).unwrap();
    let route = bus.prepare_loan_route(&original, setup).unwrap();
    let tx = match path {
        3 | 6 | 7 => bus.reserve_owned(route, reserved),
        _ => bus.reserve_loan(route, &original),
    }.unwrap();
    let bytes: &[u8] = if path < 6 { b"original" } else { b"" };
    bus.slot_mut(&tx).unwrap().copy_from_slice(bytes);
    if path == 4 { bus.close_route(route).unwrap(); }
    let mark = bus.loan_drain_mark();
    let consuming_grant = matches!(offer, WriterOffer::Grant) && (1..=4).contains(&path);
    let mut retry = Some(tx);
    let token = match offer {
        WriterOffer::Issued(cap) => {
            let name = retry.as_ref().unwrap();
            TxReservation::issue(name.origin(), name.slot(), name.generation(), cap)
        }
        WriterOffer::Grant => retry.take().unwrap(),
    };
    let cap = token.capacity();
    let mut unexposed = true;
    let mut kept = true;
    let result = match path {
        0 => {
            let result = bus.slot_mut(&token).map(|_| ());
            if retry.is_none() { retry = Some(token); }
            result
        }
        1 | 4 => bus.commit_loan(token, Some(4)).map_err(|e| {
            unexposed = e.exposure() == Exposure::NotExposed;
            e.status()
        }),
        2 => bus.abort_loan(token).map_err(|e| e.status()),
        _ => {
            let payload = match path {
                6 => Some(&b""[..]),
                7 => None,
                _ => Some(&b"replaced"[..]),
            };
            let mut header = UAttributesRef::publish(
                UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0002),
                TopicAddress::new(&topic).unwrap(),
            ).unwrap();
            header.encoding = payload.map(|_| EncodingId(1));
            let other = Frame::describe(&header, payload, WireFormatId(1)).unwrap();
            let result = bus.handoff(token, &other, payload);
            kept = false;
            result.map_err(|e| {
                unexposed = e.exposure() == Exposure::NotExposed;
                let status = e.status();
                let reservation = e.into_reservation();
                kept = reservation.as_ref().is_some_and(|r| (r.origin(),r.slot(),r.generation(),r.capacity()) == (TransportOrigin(1),0,0,cap));
                if path != 3 { retry = reservation; }
                status
            })
        }
    };
    let code = result.map_or_else(|e| e.raw_code(), |()| 0);
    if consuming_grant {
        let free = bus.free_slots();
        let got = match bus.try_receive_loan(route, bus.loan_drain_mark()) {
            Err(status) => status.raw_code().to_string(),
            Ok(RxPoll::Empty) => "-".to_string(),
            Ok(RxPoll::Frame(rx)) => {
                let payload = shown_payload(bus.view(&rx).unwrap()).0;
                bus.return_loan(rx).unwrap();
                payload
            }
            Ok(RxPoll::WorkLimit) => "limit".to_string(),
        };
        return (format!("{code},{free},{got},{}", bus.free_slots()), format!("{path}-{cap}"));
    }
    let unchanged = mark == bus.loan_drain_mark() && bus.free_slots() == 0
        && retry.as_ref().is_some_and(|t| bus.slot_mut(t).is_ok_and(|s| s == bytes));
    let recovered = retry.is_some_and(|t| match path {
        3 | 6 | 7 => bus.abort_owned(t).is_ok(),
        5 => {
            if bus.commit_loan(t, Some(8)).is_err() { return false; }
            let Ok(RxPoll::Frame(rx)) = bus.try_receive_loan(route, bus.loan_drain_mark()) else { return false };
            bus.lease_meta(&rx) == Ok(&original) && bus.view(&rx) == Ok(Some(bytes))
                && bus.return_loan(rx).is_ok()
        }
        _ => bus.abort_loan(t).is_ok(),
    });
    (format!("{code},{},{},{},{},{}", flag(unexposed), flag(kept), flag(unchanged),
        flag(recovered), bus.free_slots()), format!("{path}-{cap}"))
}

// A refusal must preserve the exact signed code, exposure and offered custody.
fn refusal_case(raw: i32, uncertain: bool, live: bool) -> (String, String) {
    use up_core::{CommitRefused, Exposure, HandoffRefused};
    let status = Code::from_raw(raw);
    let x = if uncertain { Exposure::Uncertain } else { Exposure::NotExposed };
    let issue = || live.then(|| TxReservation::issue(TransportOrigin(11), 2, 7, 48));
    let commit = CommitRefused::new(status, x)
        .map_or("-".to_owned(), |e| format!("{}:{}", e.status().raw_code(), flag(e.exposure() == x)));
    let handoff = match HandoffRefused::new(status, x, issue()) {
        Ok(e) => format!("{}:{}:{}", e.status().raw_code(), flag(e.exposure() == x), flag(e.into_reservation() == issue())),
        Err(ticket) => format!("-:{}", flag(ticket == issue())),
    };
    (format!("{commit},{handoff}"), format!("{}{}{}", flag(raw == 0), flag(uncertain), flag(live)))
}

fn delivery_case(room: usize) -> (String, String) {
    use up_core::{deliver_loan, DeliveryError};
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let mut bus = Loopback::<1, 8, 0, 0>::new(TransportOrigin(1));
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 8).unwrap();
    let meta = script_frame(&topic, Some(4)).unwrap();
    let route = bus.prepare_loan_route(&meta, setup).unwrap();
    up_core::publish_copy(&mut bus, route, &meta, Some(b"abcd")).unwrap();
    let mark = bus.loan_drain_mark();
    let mut received = script_frame(&topic, None).unwrap();
    let mut out = [0xEE; 8];
    let copied = deliver_copy(&mut bus, route, mark, &mut received, &mut out[..room]);
    let (status, preserved, result) = match copied {
        Err(DeliveryError::Retained(e, loan)) => {
            let intact = bus.free_slots() == 0 && received == script_frame(&topic, None).unwrap()
                && out == [0xEE; 8] && bus.view(&loan) == Ok(Some(&b"abcd"[..]))
                && bus.lease_meta(&loan) == Ok(&meta);
            (e.raw_code(), intact, deliver_loan(&mut bus, loan, &mut received, &mut out))
        }
        other => (0, true, other),
    };
    let delivered = result == Ok(RxCopy::Frame { payload_len: Some(4) })
        && received == meta && out[4..] == [0xEE; 4];
    (format!("{status},{},{},{},{}", flag(preserved), flag(delivered), hex_of(&out[..4]), bus.free_slots()),
        if room < 4 { "retry" } else { "fits" }.into())
}

fn fixed_case(written: u32) -> (String, String) {
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let mut bus = Loopback::<1, 64, 0, 0>::new(TransportOrigin(1));
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 64).unwrap();
    let meta = script_frame(&topic, Some(48)).unwrap();
    let route = bus.prepare_loan_route(&meta, setup.with_sizing(PayloadSizing::Fixed)).unwrap();
    let tx = bus.reserve_loan(route, &meta).unwrap();
    let grant = tx.capacity();
    let status = bus.commit_loan(tx, Some(written)).map_or_else(|e| e.status().raw_code(), |()| 0);
    (format!("{grant},{status},{}", bus.free_slots()), written.to_string())
}

// Exercise all three public paths on the same prepared endpoints. Each run
// starts with one credit. A refused owned writer must still be abortable.
fn endpoint_case(case: usize) -> (String, String) {
    use up_core::UOwnedTransportCore;
    let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
    let other = UUri::parse(b"/10AB/1/1/8002").unwrap();
    let first = UUri::parse(b"//first/FFFF/FFFF/FF/FFFF").unwrap();
    let second = UUri::parse(b"//second/FFFF/FFFF/FF/FFFF").unwrap();
    let bound = (case >= 3).then_some(&first);
    let source = if case == 1 { &other } else { &topic };
    let sink = match case { 2 | 3 => Some(&first), 5 => Some(&second), _ => None };
    let frame = |source: &UUri, sink: Option<&UUri>| {
        let a = UAttributesRef {
            kind: Some(UMessageType::Publish),
            id: Some(UUID::from_words(0x0190_0000_0000_7abc, 0x8000_0000_0000_0001)),
            source: Some(source), sink, ..UAttributesRef::empty()
        };
        a.validate(false).unwrap();
        Frame::for_len(&a, None, WireFormatId(1)).unwrap()
    };
    let prepared = frame(&topic, bound);
    let offered = frame(source, sink);
    let setup = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::Bidirectional, 8, 8).unwrap();
    let mut result = Vec::new();
    for path in 0..3 {
        let mut bus = Loopback::<1, 8, 0, 0>::new(TransportOrigin(1));
        let route = bus.prepare_loan_route(&prepared, setup).unwrap();
        let mut recovered = true;
        let status = match path {
            0 => bus.send(route, &offered, None).map_err(|e| e.status()),
            1 => bus.reserve_loan(route, &offered).and_then(|tx| bus.commit_loan(tx, None).map_err(|e| e.status())),
            _ => {
                let tx = bus.reserve_owned(route, None).unwrap();
                bus.handoff(tx, &offered, None).map_err(|e| {
                    let code = e.status();
                    recovered = e.into_reservation().is_some_and(|t| bus.abort_owned(t).is_ok());
                    code
                })
            }
        };
        let credits = bus.free_slots();
        let delivered = match bus.try_receive_loan(route, bus.loan_drain_mark()).unwrap() {
            RxPoll::Frame(rx) => {
                assert_eq!(bus.lease_meta(&rx).unwrap(), &offered);
                bus.return_loan(rx).unwrap();
                true
            }
            RxPoll::Empty => false,
            RxPoll::WorkLimit => panic!("unexpected work limit"),
        };
        result.push(format!("{},{credits},{},{},{}", status.map_or_else(|e| e.raw_code(), |()| 0),
            flag(delivered), flag(recovered), bus.free_slots()));
    }
    (result.join(","), case.to_string())
}

fn run_transport(op: &str, a: &[&str]) -> (String, String) {
    let n = |i: usize| a[i].parse::<u64>().unwrap();
    match op {
        "tf" => {
            let topic = UUri::parse(b"/10AB/1/1/8001").unwrap();
            let align = RouteSetup::new(AdmissionPath::DirectTrustedSealed, RouteDirection::SendOnly, n(0) as u32, 8);
            let (reserved, written) = (optional(n(1)), optional(n(2)));
            let sizing = if n(3) == 1 { PayloadSizing::Fixed } else { PayloadSizing::Bounded };
            let narrow = |len: Option<usize>| len.map(|len| len as u32);
            let admits = sizing.admits(narrow(reserved), narrow(written));
            let header = UAttributesRef {
                source: Some(&topic),
                encoding: (n(4) > 0).then(|| EncodingId((n(4) - 1) as u16)),
                ..UAttributesRef::empty()
            };
            let made = Frame::for_len(&header, reserved, WireFormatId(1));
            let described = match &made {
                Ok(frame) => frame.payload_len().map_or("absent".into(), |len| len.to_string()),
                Err(e) => e.raw_code().to_string() + "!",
            };
            let branch = format!("{}{}{}",flag(align.is_ok()),flag(admits),flag(made.is_ok()));
            let recorded = match made {
                Ok(mut frame) => {
                    let success = frame.record_written(sizing,narrow(written)).is_ok();
                    format!("{},{}",flag(success),frame.payload_len().map_or("absent".into(),|n| n.to_string()))
                }
                Err(_) => "na,na".to_string(),
            };
            (format!("{},{},{described},{recorded}",flag(align.is_ok()),flag(admits)), branch)
        }
        "tr" => refusal_case(a[0].parse().unwrap(), n(1) == 1, n(2) == 1),
        "td" => delivery_case(n(0) as usize),
        "te" => endpoint_case(n(0) as usize),
        "tz" => fixed_case(n(0) as u32),
        "tx" => {
            let (path, cap) = (n(0), n(1) as u32);
            let offer = if (path == 0 && cap == 8) || path >= 5 {
                WriterOffer::Grant
            } else {
                WriterOffer::Issued(cap)
            };
            checked_writer(path, offer)
        }
        "tg" => checked_writer(n(0), WriterOffer::Grant),
        "th" => transmit(n(0) as usize,n(1),n(2)),
        "ts" => {
            let steps: Vec<u64> = (3..a.len()).map(n).collect();
            match n(0) {
                1 => script::<1>(n(1) == 1, n(2), &steps),
                2 => script::<2>(n(1) == 1, n(2), &steps),
                _ => script::<3>(n(1) == 1, n(2), &steps),
            }
        }
        _ => ("invalid-op".into(), "invalid-op".into()),
    }
}

fn main() {
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let f: Vec<&str> = line.split('\t').collect();
        if URI_OPS.contains(&f[1]) {
            let (out, branch) = run_uri(f[1], &f[2..]);
            println!("{}\t{}\tout={}\tbranch={}", f[0], f[1], out, branch);
            continue;
        }
        if ATTRIBUTE_OPS.contains(&f[1]) {
            let (out, branch) = run_attributes(f[1], &f[2..]);
            println!("{}\t{}\tout={}\tbranch={}", f[0], f[1], out, branch);
            continue;
        }
        if TRANSPORT_OPS.contains(&f[1]) {
            let (out, branch) = run_transport(f[1], &f[2..]);
            println!("{}\t{}\tout={}\tbranch={}", f[0], f[1], out, branch);
            continue;
        }
        let out = run(&f[1..].join(" "));
        let shown = if out.is_empty() { "-" } else { out.as_str() };
        let branch = uvh_branch(f[1], &f[2..], &out);
        println!("{}\t{}\tout={}\tbranch={}", f[0], f[1], shown, branch);
    }
}
