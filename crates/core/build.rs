fn main() {
    // `vr4300_jit` and `x86_jit`: the recompiler is built (feature on and a
    // host Cranelift supports).
    println!("cargo::rustc-check-cfg=cfg(vr4300_jit)");
    println!("cargo::rustc-check-cfg=cfg(x86_jit)");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let host = arch == "x86_64" || arch == "aarch64";
    for (feature, cfg) in [
        ("CARGO_FEATURE_VR4300_JIT", "vr4300_jit"),
        ("CARGO_FEATURE_X86_JIT", "x86_jit"),
    ] {
        if host && std::env::var_os(feature).is_some() {
            println!("cargo::rustc-cfg={cfg}");
        }
    }
}
