// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "haiku" {
        println!("cargo:rerun-if-changed=cpp/mission_control_bridge.cpp");
        println!("cargo:rerun-if-env-changed=HAIKU_SYSROOT");
        let sysroot = std::env::var("HAIKU_SYSROOT").unwrap_or_else(|_| {
            "/home/ltouati/projects/haiku/haiku-nvmm/generated.x86_64/cross-tools-x86_64/sysroot"
                .to_string()
        });
        let inc = format!("{}/boot/system/develop/headers", sysroot);
        let inc_os = format!("{}/os", inc);
        let inc_priv = format!("{}/private", inc);
        cc::Build::new()
            .cpp(true)
            .file("cpp/mission_control_bridge.cpp")
            .include(&inc)
            .include(&inc_os)
            .include(format!("{}/app", inc_os))
            .include(format!("{}/interface", inc_os))
            .include(format!("{}/storage", inc_os))
            .include(format!("{}/support", inc_os))
            .include(&inc_priv)
            .include(format!("{}/interface", inc_priv))
            .include(format!("{}/app", inc_priv))
            .flag("-std=c++17")
            .flag("-fno-exceptions")
            .flag("-Wall")
            .flag("-Wextra")
            .compile("mission_control_bridge");
        println!("cargo:rustc-link-lib=be");
    }
}
