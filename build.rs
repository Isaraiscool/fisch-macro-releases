// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Embeds the app icon into `fisch-macro.exe` only; the seller-only keygen keeps the default icon.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon/fisch-macro.rc");
    println!("cargo:rerun-if-changed=assets/icon/fisch-macro.ico");
    println!("cargo:rerun-if-changed=assets/icon/fisch-macro.manifest");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_resource::compile_for("assets/icon/fisch-macro.rc", ["fisch-macro"], embed_resource::NONE)
            .manifest_required()
            .expect("embedding the app icon");
    }
}
