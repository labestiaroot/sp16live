use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(val) => PathBuf::from(val),
        Err(err) => {
            eprintln!("sp16-dsp build.rs: missing CARGO_MANIFEST_DIR: {err}");
            process::exit(1);
        }
    };

    let neon_root = manifest_dir.join("../../native/sp16-neon");
    let inc_dir = neon_root.join("include");
    let src_dir = neon_root.join("src");
    let hdr_file = inc_dir.join("sp16_neon.h");

    let sources = [
        src_dir.join("sp16_neon_fp.c"),
        src_dir.join("sp16_neon_mix.c"),
        src_dir.join("sp16_neon_filter.c"),
        src_dir.join("sp16_neon_resample.c"),
    ];

    println!("cargo:rerun-if-changed={}", hdr_file.display());
    for src in &sources {
        println!("cargo:rerun-if-changed={}", src.display());
    }

    let mut build = cc::Build::new();
    build.include(&inc_dir);
    for src in &sources {
        build.file(src);
    }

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

        if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") {
            build
                .flag("-mfpu=neon")
                .flag("-march=armv7-a")
                .flag("-mfloat-abi=hard");
        }
    }

    if let Err(err) = build.try_compile("sp16_neon") {
        eprintln!("sp16-dsp build.rs: failed to compile sp16_neon: {err}");
        process::exit(1);
    }
}
