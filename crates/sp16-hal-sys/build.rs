use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(val) => PathBuf::from(val),
        Err(err) => {
            eprintln!("sp16-hal-sys build.rs: missing CARGO_MANIFEST_DIR: {err}");
            process::exit(1);
        }
    };

    let hal_root = manifest_dir.join("../../native/sp16-hal-612");
    let inc_dir = hal_root.join("include");
    let src_file = hal_root.join("src/sp16_hal_612.c");
    let hw_src_file = hal_root.join("src/sp16_hal_hw_612.c");
    let hdr_file = inc_dir.join("sp16_hal_612.h");

    println!("cargo:rerun-if-changed={}", src_file.display());
    println!("cargo:rerun-if-changed={}", hw_src_file.display());
    println!("cargo:rerun-if-changed={}", hdr_file.display());

    let mut build = cc::Build::new();
    build.include(&inc_dir).file(&src_file).file(&hw_src_file);

    let is_msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !is_msvc {
        build
            .flag("-std=c11")
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-Werror")
            .flag("-pedantic")
            .flag("-ffp-contract=off")
            .flag("-fno-fast-math");
    }

    if let Err(err) = build.try_compile("sp16_hal_612") {
        eprintln!("sp16-hal-sys build.rs: failed to compile sp16_hal_612: {err}");
        process::exit(1);
    }
}
