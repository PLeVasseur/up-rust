// SPDX-License-Identifier: Apache-2.0
//! CLI runner for the `up-core` Rust-vs-Lean Differential Random Testing (DRT) oracle.

use std::path::PathBuf;
use std::process::ExitCode;

use up_rust_diag_drt::{DEFAULT_SEED, default_oracle_path, run_full_drt};

fn parse_seed(raw: &str) -> Result<u64, String> {
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "invalid --seed value '{raw}': expected hexadecimal digits after 0x prefix"
            ));
        }
        return u64::from_str_radix(hex, 16)
            .map_err(|e| format!("invalid --seed value '{raw}': {e}"));
    }
    raw.parse::<u64>()
        .map_err(|e| format!("invalid --seed value '{raw}': {e}"))
}

fn parse_args() -> Result<(PathBuf, u64), String> {
    let mut oracle = default_oracle_path();
    let mut seed = DEFAULT_SEED;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--oracle" => {
                let val = args
                    .next()
                    .ok_or_else(|| "--oracle requires a path argument".to_owned())?;
                oracle = PathBuf::from(val);
            }
            "--seed" => {
                let val = args.next().ok_or_else(|| {
                    "--seed requires a u64 argument (decimal or 0x-prefixed hex)".to_owned()
                })?;
                seed = parse_seed(&val)?;
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}' (supported: --oracle <PATH>, --seed <U64|0xHEX>)"
                ));
            }
        }
    }
    Ok((oracle, seed))
}

fn main() -> ExitCode {
    let (oracle, seed) = match parse_args() {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };

    match run_full_drt(&oracle, seed) {
        Ok((report, live_neg)) => {
            println!(
                "DRT PASS: {}/{} vectors matched (0 divergences, seed=0x{seed:016x}); negative controls PASS (comparator=1/1, live_oracle={live_neg}/{live_neg})",
                report.matched, report.total
            );
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_SEED, parse_seed};

    #[test]
    fn parse_seed_accepts_decimal_and_hex() -> Result<(), String> {
        let cases = [
            ("0", 0u64),
            ("42", 42u64),
            ("18446744073709551615", u64::MAX),
            ("0x0", 0u64),
            ("0x2a", 42u64),
            ("0X2A", 42u64),
            ("0x5550434f52454452", DEFAULT_SEED),
            ("0X5550434F52454452", DEFAULT_SEED),
            ("0xffffffffffffffff", u64::MAX),
        ];
        for (input, expected) in cases {
            let actual = parse_seed(input)?;
            if actual != expected {
                return Err(format!(
                    "parse_seed({input:?}) = {actual:#x}, expected {expected:#x}"
                ));
            }
        }
        let roundtrip = format!("0x{DEFAULT_SEED:016x}");
        let parsed = parse_seed(&roundtrip)?;
        if parsed != DEFAULT_SEED {
            return Err(format!(
                "formatted seed roundtrip mismatch: {parsed:#x} != {DEFAULT_SEED:#x}"
            ));
        }
        Ok(())
    }

    #[test]
    fn parse_seed_rejects_malformed_and_overflow() -> Result<(), String> {
        let bad = [
            "",
            "0x",
            "0X",
            "0x+1",
            "0x-1",
            "0xzz",
            "0x10000000000000000",
            "18446744073709551616",
            "not-a-seed",
        ];
        for input in bad {
            if let Ok(val) = parse_seed(input) {
                return Err(format!(
                    "expected parse_seed({input:?}) to fail, got {val:#x}"
                ));
            }
        }
        Ok(())
    }
}
