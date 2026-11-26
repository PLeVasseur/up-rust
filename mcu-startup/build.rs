//! Select the exact owned model and expose its linker script to final binaries.
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_UP_RUST_NATIVE32_MODEL");
    println!("cargo:rustc-check-cfg=cfg(up_rust_native32_model, values(\"cortex-m7-an500\", \"riscv32-sifive-e\"))");
    let target = env::var("TARGET").expect("Cargo TARGET");
    let model = env::var("CARGO_CFG_UP_RUST_NATIVE32_MODEL").unwrap_or_default();
    let script = match (target.as_str(), model.as_str()) {
        ("thumbv7em-none-eabihf", "cortex-m7-an500") => "link/cortex-m7-an500.x",
        ("riscv32imac-unknown-none-elf", "riscv32-sifive-e") => "link/riscv32-sifive-e.x",
        _ => panic!(
            "up-rust-mcu-startup requires thumbv7em-none-eabihf with \
             --cfg up_rust_native32_model=\"cortex-m7-an500\", or \
             riscv32imac-unknown-none-elf with \
             --cfg up_rust_native32_model=\"riscv32-sifive-e\""
        ),
    };
    // Compilation-time filesystem work, never code linked into the MCU image.
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    fs::copy(script, out.join("up-rust-mcu.x")).expect("copy owned linker script");
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed={script}");
    // A library's rustc-link-arg does not configure a dependent binary. The
    // selected application build passes -C link-arg=-Tup-rust-mcu.x explicitly.
}
