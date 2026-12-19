fn main() {
    // `vr4300_jit`: the VR4300 recompiler is built (feature on and a host
    // Cranelift supports).
    println!("cargo::rustc-check-cfg=cfg(vr4300_jit)");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if std::env::var_os("CARGO_FEATURE_VR4300_JIT").is_some()
        && (arch == "x86_64" || arch == "aarch64")
    {
        println!("cargo::rustc-cfg=vr4300_jit");
    }
}
