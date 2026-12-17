use std::{env, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-changed=src/clock.c");
    println!("cargo:rerun-if-changed=src/notify.h");
    let mac = env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos";
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("clock.bin");
    let mut cmd = cc::Build::new().get_compiler().to_command();
    cmd.args([
        "-O2",
        "-fPIC",
        if mac { "-dynamiclib" } else { "-shared" },
        "src/clock.c",
        "-o",
    ])
    .arg(out);
    if !mac {
        cmd.args(["-ldl", "-pthread"]);
    }
    assert!(
        cmd.status().expect("C compiler required").success(),
        "cannot build deterministic fixture clock"
    );
}
