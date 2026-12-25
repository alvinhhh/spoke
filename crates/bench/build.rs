//! Records the compiler, the profile and the sources behind this binary.
use std::{env, fs, path::Path, process::Command};

#[path = "src/sources.rs"]
mod sources;

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("set by cargo");
    let root = Path::new(&manifest)
        .ancestors()
        .nth(2)
        .expect("workspace root");
    for input in sources::inputs(root) {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    println!(
        "cargo:rustc-env=SPOKE_BENCH_SOURCES={}",
        sources::digest(root)
    );

    let text = fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    let release: Vec<&str> = text
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[profile.release]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.is_empty())
        .collect();
    println!("cargo:rustc-env=SPOKE_BENCH_RELEASE={}", release.join(", "));
    // Cargo applies these over the manifest.
    let overrides: Vec<String> = env::vars()
        .filter(|(name, _)| name.starts_with("CARGO_PROFILE_RELEASE_"))
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    println!(
        "cargo:rustc-env=SPOKE_BENCH_OVERRIDES={}",
        overrides.join(", ")
    );

    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = Command::new(rustc).arg("-Vv").output().map_or_else(
        |_| String::new(),
        |out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .replace(['\r', '\n'], "; ")
        },
    );
    println!("cargo:rustc-env=SPOKE_BENCH_RUSTC={version}");
    for (name, variable) in [
        ("SPOKE_BENCH_PROFILE", "PROFILE"),
        ("SPOKE_BENCH_OPT", "OPT_LEVEL"),
        ("SPOKE_BENCH_TARGET", "TARGET"),
        ("SPOKE_BENCH_FLAGS", "CARGO_ENCODED_RUSTFLAGS"),
    ] {
        let value = env::var(variable)
            .unwrap_or_default()
            .replace('\u{1f}', " ");
        println!("cargo:rustc-env={name}={value}");
    }
}
