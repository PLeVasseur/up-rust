// SPDX-License-Identifier: Apache-2.0
//! G10 driver linked against the byte-identical `up_core` rlib built in scratch.
#![forbid(unsafe_code)]

use std::cmp::Ordering;
use up_core::hex;
use up_core::{HexError, RefusalCode, UCode, UStatus, UStatusCode};
use up_core::{UuidError, UuidIssuer, UuidV7State, UUID};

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
            let rt = UUID::parse_hyphenated(&id.to_hyphenated()) == Ok(id)
                && UUID::from_be_bytes(id.to_be_bytes()) == id
                && id.clone() == id;
            format!(
                "{},{},{},{},{},{},{},{},{},{}",
                id.timestamp_ms(),
                id.version(),
                id.variant(),
                flag(id.is_uprotocol()),
                id.as_u128(),
                utext(id),
                hex_of(&id.to_be_bytes()),
                id.msb(),
                id.lsb(),
                flag(rt)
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

fn main() {
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let f: Vec<&str> = line.split('\t').collect();
        let out = run(&f[1..].join(" "));
        let shown = if out.is_empty() { "-" } else { out.as_str() };
        let branch = uvh_branch(f[1], &f[2..], &out);
        println!("{}\t{}\tout={}\tbranch={}", f[0], f[1], shown, branch);
    }
}
