//! Path and CMake-cache helpers for build.rs, kept in their own file so `tests/build_support.rs` can test them on
//! every platform (a build script has no test harness of its own).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `fs::canonicalize`, minus the verbatim prefix it adds on Windows.
///
/// On Windows `fs::canonicalize` returns `\\?\C:\...` (or `\\?\UNC\server\share\...`). CMake accepts such a path,
/// but the Visual Studio generator writes it into the .vcxproj files and MSBuild/cl.exe then cannot open a single
/// source file (error C1083). The plain form `C:\...` names the same directory.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path).map(strip_verbatim)
}

/// Turns `\\?\C:\x` into `C:\x` and `\\?\UNC\server\share\x` into `\\server\share\x`; returns any other path as is.
///
/// Only the drive and UNC forms are rewritten: other verbatim paths (`\\?\Volume{...}\`, device paths) have no
/// plain spelling, so they are left alone.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path;
    };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b.len() == 2 || b[2] == b'\\')
        {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Reads `KEY:TYPE=value` out of CMakeCache.txt.
pub fn cache_value(cache: &str, key: &str) -> Option<String> {
    cache.lines().find_map(|l| {
        l.strip_prefix(&format!("{key}:"))?
            .split_once('=')
            .map(|(_, v)| v.to_string())
    })
}

/// The first of `keys` that CMakeCache.txt sets to a non-empty value.
///
/// FindOpenSSL caches `OPENSSL_SSL_LIBRARY` everywhere but MSVC; there it caches `SSL_EAY_RELEASE` (and
/// `LIB_EAY_RELEASE` for libcrypto) and only derives the `OPENSSL_*` names as plain variables.
pub fn first_cache_value(cache: &str, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| cache_value(cache, k))
        .find(|v| !v.is_empty() && !v.ends_with("-NOTFOUND"))
}

/// The directory and the `rustc-link-lib` name of a library file.
///
/// Unix linkers add the `lib` prefix themselves (`-lssl` finds `libssl.a`), so it is dropped. MSVC's linker takes the
/// file name as is (`libssl` means `libssl.lib`), so a `.lib` keeps its prefix.
pub fn link_dir_and_name(lib_path: &str) -> Option<(PathBuf, String)> {
    let p = Path::new(lib_path);
    let stem = p.file_stem()?.to_str()?;
    let msvc = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lib"));
    let name = if msvc {
        stem
    } else {
        stem.strip_prefix("lib").unwrap_or(stem)
    };
    Some((p.parent()?.to_path_buf(), name.to_string()))
}
