// SPDX-License-Identifier: Apache-2.0
//! G10 driver linked against the byte-identical `up_core` rlib built in scratch.
#![forbid(unsafe_code)]

use up_core::hex;
use up_core::{HexError, RefusalCode, UCode, UStatus, UStatusCode};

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

fn run(line: &str) -> String {
    let w: Vec<&str> = line.split(' ').collect();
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
