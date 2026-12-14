// The context menu's DLL goes inside episodist.exe (written out when the menu is added), so the
// program is one file. build/build.sh builds the DLL first and names it in EPISODIST_SHELL_DLL;
// without it (Linux, tests) the program has none and cannot add the menu.
// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    println!("cargo:rerun-if-env-changed=EPISODIST_SHELL_DLL");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("episodist_shell.dll");
    let dll = std::env::var("EPISODIST_SHELL_DLL").ok().filter(|p| std::path::Path::new(p).exists());
    match dll {
        Some(p) => {
            println!("cargo:rerun-if-changed={p}");
            std::fs::copy(&p, &out).expect("cannot copy the context menu DLL");
        }
        None => std::fs::write(&out, b"").unwrap(),
    }
    for f in ["package/episodist.msix", "package/episodist.cer", "package/episodist.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
}
