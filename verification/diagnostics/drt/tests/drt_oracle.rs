// SPDX-License-Identifier: Apache-2.0
//! Integration tests for the `up-core` Rust-vs-Lean DRT harness.

use up_rust_diag_drt::{
    DEFAULT_SEED, LIVE_NEGATIVE_CONTROLS, TOTAL_VECTORS, default_oracle_path, generate_corpus,
    run_full_drt, verify_comparator_negative_control,
};

#[test]
fn drt_corpus_and_comparator_negative_control() -> Result<(), String> {
    let corpus = generate_corpus(DEFAULT_SEED)?;
    if corpus.len() != TOTAL_VECTORS {
        return Err(format!(
            "expected {TOTAL_VECTORS} DRT vectors, got {}",
            corpus.len()
        ));
    }
    // Verify corpus non-degeneracy across all 8 categories (both accept and reject paths,
    // plus policy/TTL/anchor/issuer boundary splits).
    let required_markers = [
        ("hex valid nibble", "hex ", ":"),
        ("hex err nibble/decode", "hex ", " err "),
        ("status ok canonical", "status ", " 1 0:1 none none "),
        ("status unrecognized raw", "status ", " 0 none none "),
        ("status refusal canonical", "status ", " 0 3:1 3 3 "),
        ("status encoding contract", "status ", ":contract"),
        ("status encoding registry", "status ", ":registry"),
        ("status encoding reserved", "status ", ":reserved"),
        ("status encoding private_use", "status ", ":private_use"),
        ("status encoding over-wide", "status ", " none"),
        ("uuid valid v7 live", "uuid ", " 7 2 1 "),
        ("uuid expired", "uuid ", " 1 none none"),
        ("uuid parsed v7", "uuid ", " lt 0 "),
        ("issuer issued and refused", "issuer ", " none "),
        ("uuri_parse ok", "uuri_parse ", " ok "),
        ("uuri_parse err", "uuri_parse ", " err"),
        ("uuri_match out_of_range", "uuri_match ", " out_of_range "),
        ("uuri_match checked hit", "uuri_match ", " ok 1 1 1 1 "),
        ("uuri_match checked miss", "uuri_match ", " ok 1 1 0 0 "),
        ("uuri_match invalid checked err", "uuri_match ", " err "),
        ("trace empty optional", "trace ", " 0 1 0 1"),
        ("trace both accepted", "trace ", " 1 1 1 1"),
        ("trace policy split", "trace ", " 1 1 0 0"),
        ("trace both rejected", "trace ", " 0 0 0 0"),
        ("attrs decode rejected", "attrs ", " 0 0 0 "),
        ("attrs valid both policies live", "attrs ", " 1 1 1 0 "),
        ("attrs policy split", "attrs ", " 1 1 0 "),
        ("attrs expired", "attrs ", " 1 none"),
        ("attrs invalid message", "attrs ", " 1 0 0 "),
    ];
    for (label, prefix, needle) in required_markers {
        let hit = corpus
            .iter()
            .any(|c| c.rust_verdict.starts_with(prefix) && c.rust_verdict.contains(needle));
        if !hit {
            return Err(format!(
                "DRT corpus coverage gap: no verdict matched '{label}' ({prefix}...{needle})"
            ));
        }
    }
    verify_comparator_negative_control(&corpus)?;
    Ok(())
}

#[test]
#[ignore = "needs Lean oracle"]
fn drt_live_rust_vs_lean_oracle() -> Result<(), String> {
    let oracle = default_oracle_path();
    let required = std::env::var("UP_CORE_DRT_REQUIRE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    if !oracle.is_file() {
        if required {
            return Err(format!(
                "UP_CORE_DRT_REQUIRE=1 but Lean oracle binary is missing at {}",
                oracle.display()
            ));
        }
        return Err(format!(
            "Lean oracle binary is missing at {} (build proofs/ up-core-drt or set UP_CORE_DRT_BIN)",
            oracle.display()
        ));
    }

    let (report, live_neg) = run_full_drt(&oracle, DEFAULT_SEED)?;
    if report.matched != TOTAL_VECTORS
        || !report.divergences.is_empty()
        || live_neg != LIVE_NEGATIVE_CONTROLS
    {
        return Err(format!(
            "unexpected DRT summary: matched={}/{}, divergences={}, live_neg={live_neg}",
            report.matched,
            report.total,
            report.divergences.len()
        ));
    }
    Ok(())
}
