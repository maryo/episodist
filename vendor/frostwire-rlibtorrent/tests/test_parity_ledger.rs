//! Keeps docs/PARITY.md honest: every row has a valid status, ported rows name a Rust item
//! (struct, enum, variant, method, field, constant, setting name, or alert type/field) that
//! actually exists on the named owner in the sources, n/a rows give a justification, and the
//! committed ledger agrees with the machine-readable rows.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

struct RustIndex {
    /// All top-level or re-exported type/module/fn/const names across `rlibtorrent/src`.
    items: BTreeSet<String>,
    /// `OwnerType -> { fn_names, field_names, const_names, enum_variants }`.
    members: BTreeMap<String, BTreeSet<String>>,
    /// `module_name -> { fn_names, struct_names, enum_names, const_names }`.
    modules: BTreeMap<String, BTreeSet<String>>,
    /// Setting constants from `rlibtorrent/src/settings/names.rs` (`group::CONST`).
    settings: BTreeSet<String>,
    /// Alert class names from `rlibtorrent/src/alert/type_ids.rs`.
    alert_types: BTreeSet<String>,
    /// Alert field names from `docs/alert-fields.tsv`.
    alert_fields: BTreeSet<String>,
}

fn read_rs_files(base: &Path, dir: &Path, out: &mut Vec<(Vec<String>, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read_rs_files(base, &path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            let rel = path.strip_prefix(base).unwrap();
            let mut mods = Vec::new();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if stem != "mod" && stem != "lib" && !stem.is_empty() {
                mods.push(stem.to_string());
            }
            if let Some(parent) = rel.parent() {
                for comp in parent.components() {
                    if let Some(name) = comp.as_os_str().to_str() {
                        if !name.is_empty() && !mods.iter().any(|m| m == name) {
                            mods.push(name.to_string());
                        }
                    }
                }
            }
            if mods.is_empty() {
                mods.push("lib".to_string());
            }
            out.push((mods, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

fn extract_ident(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

fn build_rust_index() -> RustIndex {
    let mut files = Vec::new();
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    read_rs_files(&src_root, &src_root, &mut files);

    let mut items = BTreeSet::new();
    let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut modules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for (mod_names, src) in &files {
        let mut local_items = BTreeSet::new();
        for m in mod_names {
            items.insert(m.clone());
        }

        let lines: Vec<&str> = src.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let trimmed = lines[i].trim();

            // `pub type Alias = Target<...>`
            if let Some(rest) = trimmed.strip_prefix("pub type ") {
                let name = extract_ident(rest);
                if !name.is_empty() {
                    items.insert(name.clone());
                    local_items.insert(name.clone());
                    if let Some(rhs) = rest.split('=').nth(1) {
                        let target = extract_ident(rhs.trim());
                        if !target.is_empty() && target != name {
                            members
                                .entry(name)
                                .or_default()
                                .insert(format!("@alias:{target}"));
                        }
                    }
                }
            }

            // `hash_type! { ... Name, LEN }`
            if trimmed.starts_with("hash_type!") && trimmed.contains('{') {
                let macro_block = collect_brace_block(&lines, &mut i);
                for ml in macro_block.lines() {
                    let mt = ml.trim();
                    if !mt.starts_with("///") && !mt.starts_with("hash_type!") && mt.contains(',') {
                        let name = extract_ident(mt);
                        if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                            items.insert(name.clone());
                            local_items.insert(name.clone());
                            if let Some(template_members) = members.get("$name").cloned() {
                                members.entry(name).or_default().extend(template_members);
                            }
                        }
                    }
                }
            }

            // `impl $name { ... }` inside macro_rules! hash_type
            if trimmed.starts_with("impl $name") && trimmed.contains('{') {
                let block = collect_brace_block(&lines, &mut i);
                index_impl_or_trait_members(
                    &block,
                    false,
                    members.entry("$name".to_string()).or_default(),
                );
            }

            // Top-level pub mod / fn / const / trait
            for kw in [
                "pub mod ",
                "pub const fn ",
                "pub fn ",
                "pub const ",
                "pub trait ",
            ] {
                if let Some(rest) = trimmed.strip_prefix(kw) {
                    let name = extract_ident(rest);
                    if !name.is_empty() {
                        items.insert(name.clone());
                        local_items.insert(name.clone());
                        if kw == "pub trait " {
                            let block = collect_brace_block(&lines, &mut i);
                            index_impl_or_trait_members(
                                &block,
                                true,
                                members.entry(name).or_default(),
                            );
                        }
                    }
                }
            }

            // `pub struct Foo { ... }` or tuple/unit struct
            if let Some(rest) = trimmed.strip_prefix("pub struct ") {
                let name = extract_ident(rest);
                if !name.is_empty() {
                    items.insert(name.clone());
                    local_items.insert(name.clone());
                    if lines[i].contains('{') {
                        let block = collect_brace_block(&lines, &mut i);
                        let entry = members.entry(name).or_default();
                        for b in block.lines() {
                            let bt = b.trim();
                            if let Some(f) = bt.strip_prefix("pub ") {
                                let fname = extract_ident(f);
                                if !fname.is_empty() {
                                    entry.insert(fname);
                                }
                            }
                        }
                    }
                }
            }

            // `pub enum Foo { ... }`
            if let Some(rest) = trimmed.strip_prefix("pub enum ") {
                let name = extract_ident(rest);
                if !name.is_empty() {
                    items.insert(name.clone());
                    local_items.insert(name.clone());
                    let block = collect_brace_block(&lines, &mut i);
                    let entry = members.entry(name).or_default();
                    for b in block.lines() {
                        let bt = b.trim();
                        if bt.starts_with("//") || bt.starts_with('#') || bt.is_empty() {
                            continue;
                        }
                        if bt.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                            let vname = extract_ident(bt);
                            if !vname.is_empty() {
                                entry.insert(vname);
                            }
                        }
                    }
                }
            }

            // `impl Foo { ... }` or `impl<...> Foo<...> { ... }`
            if trimmed.starts_with("impl") && trimmed.contains('{') {
                if let Some((_trait_part, after_for)) = trimmed.split_once(" for ") {
                    let owner = extract_ident(after_for.trim());
                    if !owner.is_empty() {
                        let block = collect_brace_block(&lines, &mut i);
                        index_impl_or_trait_members(
                            &block,
                            true,
                            members.entry(owner).or_default(),
                        );
                    }
                } else if let Some(owner) = parse_impl_owner(trimmed) {
                    let block = collect_brace_block(&lines, &mut i);
                    index_impl_or_trait_members(&block, false, members.entry(owner).or_default());
                }
            }

            // `flag_type! { ... Name(u64) { CONST = 0, ... } }`
            if trimmed.starts_with("flag_type!") && trimmed.contains('{') {
                let block = collect_brace_block(&lines, &mut i);
                index_flag_macro(&block, &mut items, &mut local_items, &mut members);
            }

            // `metric_names! { CONST = "name", ... }`
            if trimmed.starts_with("metric_names!") && trimmed.contains('{') {
                let block = collect_brace_block(&lines, &mut i);
                for ml in block.lines() {
                    let mt = ml.trim();
                    if !mt.starts_with("//")
                        && mt.contains(" = ")
                        && mt.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    {
                        let cname = extract_ident(mt);
                        if !cname.is_empty() {
                            items.insert(cname.clone());
                            local_items.insert(cname);
                        }
                    }
                }
            }

            i += 1;
        }

        for m in mod_names {
            modules
                .entry(m.clone())
                .or_default()
                .extend(local_items.iter().cloned());
        }
    }

    // Resolve `@alias:Target` entries for type aliases (e.g. BloomFilter128 -> BloomFilter)
    let snapshot = members.clone();
    for set in members.values_mut() {
        let targets: Vec<String> = set
            .iter()
            .filter_map(|m| m.strip_prefix("@alias:").map(str::to_string))
            .collect();
        for target in targets {
            if let Some(target_members) = snapshot.get(&target) {
                set.extend(target_members.iter().cloned());
            }
        }
    }

    // Parse settings/names.rs
    let mut settings = BTreeSet::new();
    let names_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/settings/names.rs");
    if let Ok(txt) = std::fs::read_to_string(&names_path) {
        let mut group = String::new();
        for line in txt.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("pub mod ") {
                group = extract_ident(rest);
            } else if let Some(rest) = t.strip_prefix("pub const ") {
                let cname = extract_ident(rest);
                if !group.is_empty() && !cname.is_empty() {
                    settings.insert(format!("{group}::{cname}"));
                }
            }
        }
    }

    // Parse alert/type_ids.rs
    let mut alert_types = BTreeSet::new();
    let tids_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/alert/type_ids.rs");
    if let Ok(txt) = std::fs::read_to_string(&tids_path) {
        for line in txt.lines() {
            if let Some(q1) = line.find('"') {
                if let Some(q2) = line[q1 + 1..].find('"') {
                    alert_types.insert(line[q1 + 1..q1 + 1 + q2].to_string());
                }
            }
        }
    }

    // Parse docs/alert-fields.tsv
    let mut alert_fields = BTreeSet::new();
    let af_path = repo().join("docs/alert-fields.tsv");
    if let Ok(txt) = std::fs::read_to_string(&af_path) {
        for line in txt.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 3 {
                alert_fields.insert(parts[1].to_string());
            }
        }
    }

    RustIndex {
        items,
        members,
        modules,
        settings,
        alert_types,
        alert_fields,
    }
}

fn collect_brace_block(lines: &[&str], idx: &mut usize) -> String {
    let mut out = String::new();
    let mut depth: i32 = 0;
    let mut started = false;
    while *idx < lines.len() {
        let line = lines[*idx];
        out.push_str(line);
        out.push('\n');
        for ch in line.chars() {
            if ch == '{' {
                depth += 1;
                started = true;
            } else if ch == '}' {
                depth -= 1;
            }
        }
        if started && depth <= 0 {
            break;
        }
        *idx += 1;
    }
    out
}

fn parse_impl_owner(header: &str) -> Option<String> {
    let before_brace = header.split('{').next()?.trim();
    let rest = before_brace.strip_prefix("impl")?.trim();
    // Skip optional `<...>` generics on `impl<T>`
    let rest = if rest.starts_with('<') {
        let mut depth = 0;
        let mut end = 0;
        for (i, ch) in rest.char_indices() {
            if ch == '<' {
                depth += 1;
            } else if ch == '>' {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
        }
        rest[end..].trim()
    } else {
        rest
    };
    let owner = extract_ident(rest);
    if owner.is_empty() {
        None
    } else {
        Some(owner)
    }
}

fn index_impl_or_trait_members(block: &str, is_trait: bool, out: &mut BTreeSet<String>) {
    let kws: &[&str] = if is_trait {
        &[
            "fn ",
            "const ",
            "pub const fn ",
            "pub unsafe fn ",
            "pub fn ",
            "pub const ",
        ]
    } else {
        &["pub const fn ", "pub unsafe fn ", "pub fn ", "pub const "]
    };
    for line in block.lines() {
        let t = line.trim();
        for kw in kws {
            if let Some(rest) = t.strip_prefix(kw) {
                let name = extract_ident(rest);
                if !name.is_empty() {
                    out.insert(name);
                }
                break;
            }
        }
    }
}

fn index_flag_macro(
    block: &str,
    items: &mut BTreeSet<String>,
    mod_set: &mut BTreeSet<String>,
    members: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let mut current: Option<String> = None;
    for line in block.lines() {
        let t = line.trim();
        if t.starts_with("//") || t.starts_with('#') || t.is_empty() || t.starts_with("flag_type!")
        {
            continue;
        }
        if current.is_none()
            && t.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && t.contains('(')
            && t.contains('{')
        {
            let name = extract_ident(t);
            if !name.is_empty() {
                items.insert(name.clone());
                mod_set.insert(name.clone());
                let set = members.entry(name.clone()).or_default();
                set.insert("NONE".to_string());
                set.insert("bits".to_string());
                set.insert("contains".to_string());
                current = Some(name);
            }
        } else if let Some(owner) = &current {
            if t.contains(" = ") && t.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                let cname = extract_ident(t);
                if !cname.is_empty() {
                    members.entry(owner.clone()).or_default().insert(cname);
                }
            }
        }
    }
}

struct Row {
    java: String,
    status: String,
    detail: String,
}

fn rows() -> Vec<Row> {
    let text =
        std::fs::read_to_string(repo().join("docs/parity-rows.tsv")).expect("docs/parity-rows.tsv");
    text.lines()
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 5, "malformed row: {l}");
            Row {
                java: f[0].to_string(),
                status: f[3].to_string(),
                detail: f[4].to_string(),
            }
        })
        .collect()
}

#[test]
fn test_every_row_has_a_valid_status() {
    for r in rows() {
        assert!(
            ["ported", "n/a", "todo"].contains(&r.status.as_str()),
            "{}: bad status {}",
            r.java,
            r.status
        );
    }
}

#[test]
fn test_ported_and_not_applicable_rows_carry_a_path_or_a_reason() {
    for r in rows() {
        if r.status != "todo" {
            assert!(
                !r.detail.trim().is_empty(),
                "{} is {} without a detail",
                r.java,
                r.status
            );
        }
    }
}

#[test]
fn test_ported_rows_name_rust_items_that_exist() {
    let idx = build_rust_index();
    for r in rows().iter().filter(|r| r.status == "ported") {
        // Verify embedded setting references: `with settings::ints::FOO`
        if let Some(pos) = r.detail.find("settings::") {
            let tail = &r.detail[pos + "settings::".len()..];
            let segs: Vec<&str> = tail.split("::").collect();
            if segs.len() >= 2 {
                let key = format!("{}::{}", extract_ident(segs[0]), extract_ident(segs[1]));
                assert!(
                    idx.settings.contains(&key),
                    "{}: unknown setting constant settings::{key}",
                    r.java
                );
            }
        }

        // Verify embedded ALERT_TYPES entry references: `(entry "foo_alert")`
        if let Some(pos) = r.detail.find("(entry \"") {
            let tail = &r.detail[pos + "(entry \"".len()..];
            if let Some(end) = tail.find('"') {
                let entry = &tail[..end];
                assert!(
                    idx.alert_types.contains(entry),
                    "{}: unknown ALERT_TYPES entry \"{entry}\"",
                    r.java
                );
            }
        }

        // Verify embedded alert field references: `(member "foo")`
        if let Some(pos) = r.detail.find("(member \"") {
            let tail = &r.detail[pos + "(member \"".len()..];
            if let Some(end) = tail.find('"') {
                let member = &tail[..end];
                assert!(
                    idx.alert_fields.contains(member),
                    "{}: unknown alert field \"{member}\"",
                    r.java
                );
            }
        }

        let tokens: Vec<&str> = r.detail.split(" / ").map(str::trim).collect();
        let mut owner: Option<String> = None;
        let mut verified_refs = 0usize;
        for t in tokens {
            if let Some(rest) = t.strip_prefix("rlibtorrent::") {
                let path_head = rest
                    .split(|c: char| c.is_whitespace() || c == '(' || c == ',')
                    .next()
                    .unwrap_or("");
                let parts: Vec<String> = path_head
                    .split("::")
                    .map(extract_ident)
                    .filter(|p| !p.is_empty())
                    .collect();
                match parts.len() {
                    1 => {
                        let name = &parts[0];
                        assert!(
                            idx.items.contains(name),
                            "{}: no Rust item `{name}`",
                            r.java
                        );
                        owner = Some(name.clone());
                        verified_refs += 1;
                    }
                    2 => {
                        let (a, b) = (&parts[0], &parts[1]);
                        check_owner_member(&idx, &r.java, a, b);
                        owner = Some(if idx.modules.contains_key(a) {
                            b.clone()
                        } else {
                            a.clone()
                        });
                        verified_refs += 1;
                    }
                    _ => {
                        let (ty, mem) = (&parts[parts.len() - 2], &parts[parts.len() - 1]);
                        check_owner_member(&idx, &r.java, ty, mem);
                        owner = Some(ty.clone());
                        verified_refs += 1;
                    }
                }
            } else if let Some(ref own) = owner {
                if !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    check_owner_member(&idx, &r.java, own, t);
                    verified_refs += 1;
                }
            }
        }
        assert!(
            verified_refs > 0,
            "{}: ported row must reference at least one `rlibtorrent::...` item (got `{}`)",
            r.java,
            r.detail
        );
    }
}

fn check_owner_member(idx: &RustIndex, java: &str, owner: &str, member: &str) {
    let upper = member.to_uppercase();
    // Settings group constant (e.g. settings::ints::DOWNLOAD_RATE_LIMIT)
    if idx.settings.contains(&format!("{owner}::{upper}")) {
        return;
    }
    // Module::Item (e.g. enums::Operation, alert::ALERT_TYPES, ed25519::sign)
    if let Some(mod_items) = idx.modules.get(owner) {
        if mod_items.contains(member) || mod_items.contains(&upper) {
            return;
        }
    }
    // Type::member / variant / field / const
    if let Some(type_members) = idx.members.get(owner) {
        if type_members.contains(member) || type_members.contains(&upper) {
            return;
        }
    }
    panic!("{java}: no public Rust member `{owner}::{member}`");
}

#[test]
fn test_committed_ledger_totals_match_the_rows() {
    let rows = rows();
    let count = |s: &str| rows.iter().filter(|r| r.status == s).count();
    let md = std::fs::read_to_string(repo().join("docs/PARITY.md")).expect("docs/PARITY.md");
    for (label, n) in [
        ("ported", count("ported")),
        ("n/a", count("n/a")),
        ("todo", count("todo")),
        ("total", rows.len()),
    ] {
        let line = format!("| {label} | {n} |");
        assert!(
            md.contains(&line),
            "PARITY.md is stale ({line} missing): run `make parity`"
        );
    }

    let trows = test_rows();
    let tcount = |s: &str| trows.iter().filter(|r| r.status == s).count();
    let summary_line = format!(
        "| Tests | {} | {} | {} | {} |",
        tcount("ported"),
        tcount("n/a"),
        tcount("todo"),
        trows.len()
    );
    assert!(
        md.contains(&summary_line),
        "PARITY.md test summary is stale ({summary_line} missing): run `make parity`"
    );
}

struct TestRow {
    java: String,
    status: String,
    detail: String,
}

fn test_rows() -> Vec<TestRow> {
    let text = std::fs::read_to_string(repo().join("docs/parity-tests.tsv"))
        .expect("docs/parity-tests.tsv");
    text.lines()
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 4, "malformed test parity row: {l}");
            TestRow {
                java: f[0].to_string(),
                status: f[2].to_string(),
                detail: f[3].to_string(),
            }
        })
        .collect()
}

fn collect_rust_test_fns() -> BTreeMap<String, BTreeSet<String>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for prefix in ["tests", "src"] {
        let base = crate_root.join(prefix);
        let mut stack = vec![base.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    let rel = p
                        .strip_prefix(&base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    let key = format!("{prefix}/{}", rel.trim_end_matches(".rs"));
                    let src = std::fs::read_to_string(&p).unwrap();
                    let lines: Vec<&str> = src.lines().collect();
                    let mut saw_test_attr = false;
                    let mut saw_ignore_attr = false;
                    let set = map.entry(key).or_default();
                    for line in &lines {
                        let t = line.trim();
                        if t == "#[test]" || t.starts_with("#[test]") {
                            saw_test_attr = true;
                            saw_ignore_attr = false;
                            continue;
                        }
                        if saw_test_attr {
                            if t.starts_with("#[ignore") {
                                saw_ignore_attr = true;
                                continue;
                            }
                            if t.starts_with("#[") || t.is_empty() || t.starts_with("//") {
                                continue;
                            }
                            if !saw_ignore_attr {
                                if let Some(rest) =
                                    t.strip_prefix("fn ").or_else(|| t.strip_prefix("pub fn "))
                                {
                                    let name = extract_ident(rest);
                                    if !name.is_empty() {
                                        set.insert(name);
                                    }
                                }
                            }
                            saw_test_attr = false;
                            saw_ignore_attr = false;
                        }
                    }
                }
            }
        }
    }
    map
}

#[test]
fn test_every_test_parity_row_is_valid_and_verified() {
    let trows = test_rows();
    assert!(!trows.is_empty(), "docs/parity-tests.tsv must not be empty");
    let rust_tests = collect_rust_test_fns();
    for r in &trows {
        assert!(
            ["ported", "n/a", "todo"].contains(&r.status.as_str()),
            "{}: bad test status {}",
            r.java,
            r.status
        );
        if r.status == "n/a" {
            assert!(
                !r.detail.trim().is_empty(),
                "{}: n/a test row must have a justification",
                r.java
            );
        } else if r.status == "ported" {
            assert!(
                !r.detail.trim().is_empty(),
                "{}: ported test row must name a Rust test function",
                r.java
            );
            for part in r.detail.split(" / ").map(str::trim) {
                let (file_key, fn_name) = part.split_once("::").unwrap_or_else(|| {
                    panic!(
                        "{}: ported test path `{part}` must be `tests/<file>::<fn>` or `src/<mod>::<fn>`",
                        r.java
                    )
                });
                let found = rust_tests
                    .get(file_key)
                    .is_some_and(|fns| fns.contains(fn_name));
                assert!(found, "{}: Rust #[test] `{part}` does not exist", r.java);
            }
        }
    }
}

#[test]
fn test_readme_parity_badge_and_report_match_ledger() {
    let rows = rows();
    let trows = test_rows();
    let api_ported = rows.iter().filter(|r| r.status == "ported").count();
    let api_na = rows.iter().filter(|r| r.status == "n/a").count();
    let api_todo = rows.iter().filter(|r| r.status == "todo").count();
    let test_ported = trows.iter().filter(|r| r.status == "ported").count();
    let test_na = trows.iter().filter(|r| r.status == "n/a").count();
    let test_todo = trows.iter().filter(|r| r.status == "todo").count();

    let combined_ported = api_ported + test_ported;
    let combined_na = api_na + test_na;
    let combined_todo = api_todo + test_todo;
    let denom = combined_ported + combined_todo;
    let pct = if denom == 0 || combined_todo == 0 {
        100
    } else {
        ((combined_ported * 100) / denom).min(99)
    };
    let color = match pct {
        100 => "brightgreen",
        90..=99 => "yellow",
        75..=89 => "orange",
        _ => "red",
    };

    let readme = std::fs::read_to_string(repo().join("README.md")).expect("README.md");
    let expected_badge = format!(
        "[![JLibtorrent parity {pct}%](https://img.shields.io/badge/JLibtorrent_parity-{pct}%25-{color})](docs/PARITY.md)"
    );
    assert!(
        readme.contains(&expected_badge),
        "README.md parity badge is stale (expected `{expected_badge}`): run `make parity`"
    );

    let expected_combined = format!(
        "| **Combined** | **{combined_ported}** | **{combined_na}** | **{combined_todo}** | **{}** |",
        rows.len() + trows.len()
    );
    assert!(
        readme.contains(&expected_combined),
        "README.md parity report table is stale (expected `{expected_combined}`): run `make parity`"
    );
}

#[test]
fn test_parity_is_100_percent() {
    let api_rows = rows();
    let test_rows = test_rows();
    assert!(
        !api_rows.is_empty(),
        "docs/parity-rows.tsv must not be empty"
    );
    assert!(
        !test_rows.is_empty(),
        "docs/parity-tests.tsv must not be empty"
    );
    let api_todos: Vec<String> = api_rows
        .into_iter()
        .filter(|r| r.status == "todo")
        .map(|r| r.java)
        .collect();
    let test_todos: Vec<String> = test_rows
        .into_iter()
        .filter(|r| r.status == "todo")
        .map(|r| r.java)
        .collect();
    assert!(
        api_todos.is_empty() && test_todos.is_empty(),
        "JLibtorrent parity dropped below 100%: {} API todo ({:?}), {} test todo ({:?})",
        api_todos.len(),
        &api_todos[..api_todos.len().min(10)],
        test_todos.len(),
        &test_todos[..test_todos.len().min(10)],
    );
}
