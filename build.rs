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
    for f in ["package/episodist.msix", "package/episodist.cer", "package/episodist.ico", "package/episodist.exe.manifest"] {
        println!("cargo:rerun-if-changed={f}");
    }
    // the manifest: no console window when started from Explorer (see the file)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("package/episodist.exe.manifest");
        println!("cargo:rustc-link-arg-bin=episodist=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=episodist=/MANIFESTINPUT:{}", manifest.display());
        // the program's icon (Explorer, the taskbar, the window): package/episodist.ico as a
        // compiled resource file, which the linker takes as it is
        let res = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
        std::fs::write(&res, icon_res(&std::fs::read("package/episodist.ico").unwrap())).unwrap();
        println!("cargo:rustc-link-arg-bin=episodist={}", res.display());
    }
}

/// A .res file with the icon's images (RT_ICON 1…n) and their directory (RT_GROUP_ICON 1).
fn icon_res(ico: &[u8]) -> Vec<u8> {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]);
    // one resource: its header (type and name as numbers), then its data, both to 4 bytes
    let entry = |out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&32u32.to_le_bytes());
        out.extend_from_slice(&[0xFF, 0xFF]);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0xFF, 0xFF]);
        out.extend_from_slice(&name.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // data version
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0x0409u16.to_le_bytes()); // language
        out.extend_from_slice(&0u32.to_le_bytes()); // version
        out.extend_from_slice(&0u32.to_le_bytes()); // characteristics
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    };
    // a .res file starts with an empty resource
    let mut out = vec![0, 0, 0, 0, 0x20, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0];
    out.extend_from_slice(&[0; 16]);
    let count = u16_at(4);
    let mut group = vec![0, 0, 1, 0];
    group.extend_from_slice(&count.to_le_bytes());
    for i in 0..count as usize {
        let at = 6 + 16 * i;
        let (size, offset) = (u32_at(at + 8) as usize, u32_at(at + 12) as usize);
        entry(&mut out, 3, i as u16 + 1, 0x1010, &ico[offset..offset + size]);
        // the directory's line: the file's, its offset replaced by the image's number
        group.extend_from_slice(&ico[at..at + 12]);
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
    }
    entry(&mut out, 14, 1, 0x1030, &group);
    out
}
