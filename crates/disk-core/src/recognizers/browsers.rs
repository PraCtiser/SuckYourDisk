use super::*;
use crate::reclaim::guards::Guards;
use anyhow::{ensure, Result};
use rusqlite::{Connection, OpenFlags as F};
use std::{fs, path::PathBuf};
const ROOTS: &[(&str, &str, &str, &str)] = &[
    (
        "Chrome",
        "chrome.exe",
        "LOCALAPPDATA",
        r"Google\Chrome\User Data",
    ),
    (
        "Edge",
        "msedge.exe",
        "LOCALAPPDATA",
        r"Microsoft\Edge\User Data",
    ),
    (
        "Brave",
        "brave.exe",
        "LOCALAPPDATA",
        r"BraveSoftware\Brave-Browser\User Data",
    ),
    ("Arc", "arc.exe", "LOCALAPPDATA", r"Arc\User Data"),
    (
        "Arc",
        "arc.exe",
        "LOCALAPPDATA",
        r"Packages\TheBrowserCompany.Arc_ttt1ap7aakyb4\LocalCache\Local\Arc\User Data",
    ),
    (
        "Vivaldi",
        "vivaldi.exe",
        "LOCALAPPDATA",
        r"Vivaldi\User Data",
    ),
    (
        "Opera",
        "opera.exe",
        "LOCALAPPDATA",
        r"Opera Software\Opera Stable\User Data",
    ),
    (
        "Opera",
        "opera.exe",
        "APPDATA",
        r"Opera Software\Opera Stable",
    ),
    ("Firefox", "firefox.exe", "APPDATA", r"Mozilla\Firefox"),
];
const DBS: &[(&str, &str)] = &[
    ("History", "urls"),
    ("History", "downloads"),
    (r"Network\Cookies", "cookies"),
    ("Cookies", "cookies"),
    ("Web Data", "autofill"),
    ("places.sqlite", "moz_places"),
    ("cookies.sqlite", "moz_cookies"),
    ("formhistory.sqlite", "moz_formhistory"),
];
const CACHE: &[&str] = &["Cache", "Code Cache", "GPUCache", "cache2"];
fn cache_roots(profile: &Path, fox: bool) -> Vec<PathBuf> {
    let mut dirs = vec![profile.to_owned()];
    if fox {
        if let (Some(base), Some(local)) = (
            std::env::var_os("APPDATA"),
            std::env::var_os("LOCALAPPDATA"),
        ) {
            if let Ok(rel) = profile.strip_prefix(base) {
                dirs.push(PathBuf::from(local).join(rel))
            }
        }
    }
    dirs
}
fn profiles(root: &Path, fox: bool) -> Vec<PathBuf> {
    let mut out = vec![];
    if fox {
        if !local(&root.join("profiles.ini")) {
            return out;
        }
        if let Ok(s) = fs::read_to_string(root.join("profiles.ini")) {
            for section in s.split('[').filter(|s| s.starts_with("Profile")) {
                if let Some(p) = section.lines().find_map(|l| l.strip_prefix("Path=")) {
                    let p = root.join(p.replace('/', "\\"));
                    if p.is_absolute()
                        && !p.components().any(|c| c == std::path::Component::ParentDir)
                    {
                        out.push(p)
                    }
                }
            }
        }
    } else {
        if let Some(s) = local(&root.join("Local State"))
            .then(|| fs::read(root.join("Local State")))
            .transpose()
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        {
            if let Some(m) = s["profile"]["info_cache"].as_object() {
                for key in m.keys() {
                    if !key.eq_ignore_ascii_case("Extensions")
                        && Path::new(key).file_name() == Some(key.as_ref())
                    {
                        out.push(root.join(key))
                    }
                }
            }
        }
        out.push(root.join("Default"));
        if root.ends_with("Opera Stable") {
            out.push(root.into())
        }
    }
    out.sort();
    out.dedup();
    out.retain(|p| {
        p.is_dir()
            && local(p)
            && !p
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("Extensions"))
    });
    out
}
fn allowed(p: &Path, table: &str) -> bool {
    DBS.iter().any(|(file, t)| *t == table && p.ends_with(file))
}
pub fn count(p: &Path, table: &str) -> Result<u64> {
    ensure!(allowed(p, table) && local(p));
    let mut url = url::Url::from_file_path(p).map_err(|_| anyhow::anyhow!("Invalid URI"))?;
    url.set_query(Some("mode=ro&immutable=1"));
    let db =
        Connection::open_with_flags(url.as_str(), F::SQLITE_OPEN_READ_ONLY | F::SQLITE_OPEN_URI)?;
    Ok(
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })? as u64,
    )
}
pub fn erase(p: &Path, table: &str) -> Result<()> {
    ensure!(allowed(p, table) && p.is_file());
    Guards::check(p.to_str().unwrap_or(""))?;
    ensure!(crate::scanner::shared::identity(p)?.links == 1);
    for ext in ["-wal", "-shm", "-journal"] {
        let other = PathBuf::from(format!("{}{ext}", p.display()));
        ensure!(
            !other.try_exists()?
                || local(&other) && crate::scanner::shared::identity(&other)?.links == 1
        )
    }
    let db = Connection::open_with_flags(p, F::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=OFF; BEGIN EXCLUSIVE; PRAGMA secure_delete=ON;")?;
    let has = |name: &str| {
        db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=? AND rootpage>0)",[name],|r|r.get::<_,bool>(0))
    };
    ensure!(has(table)? && !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND tbl_name IN (?, 'moz_historyvisits','visits','downloads_url_chains'))",[table],|r|r.get::<_,bool>(0))?,"Unexpected schema");
    let aux = match table {
        "urls" => "visits",
        "downloads" => "downloads_url_chains",
        "moz_places" => "moz_historyvisits",
        _ => "",
    };
    if has(aux)? {
        db.execute(&format!("DELETE FROM {aux}"), [])?;
    }
    if table == "moz_places" && has("moz_bookmarks")? {
        db.execute("DELETE FROM moz_places WHERE id NOT IN (SELECT fk FROM moz_bookmarks WHERE fk IS NOT NULL)",[])?;
    } else {
        db.execute(&format!("DELETE FROM {table}"), [])?;
    }
    db.execute_batch("COMMIT; VACUUM;")?;
    Ok(())
}
fn roots() -> impl Iterator<Item = (&'static str, PathBuf)> {
    ROOTS.iter().filter_map(|&(name, _, var, s)| {
        Some((name, PathBuf::from(std::env::var_os(var)?).join(s)))
    })
}
pub(super) fn collect(t: &ScanTree, out: &mut Vec<Thing>) {
    for (name, root) in roots() {
        let fox = name == "Firefox";
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for base in cache_roots(&root, fox) {
            let parent = if fox {
                base.join("Profiles")
            } else {
                base.clone()
            };
            let Some(n) = t.find(&parent.to_string_lossy()) else {
                continue;
            };
            let profiles = t
                .children(n)
                .iter()
                .copied()
                .filter(|&j| {
                    let node = &t.nodes[j];
                    node.dir && !node.name.eq_ignore_ascii_case("Extensions")
                })
                .chain(base.ends_with("Opera Stable").then_some(n));
            for j in profiles {
                for &k in t.children(j) {
                    let node = &t.nodes[k];
                    if !node.dir
                        || !CACHE.iter().any(|c| node.name.eq_ignore_ascii_case(c))
                        || !seen.insert(k)
                    {
                        continue;
                    }
                    let mut i = item(&node.name, &t.path(k), t.size(k), Tier::Regenerable, "");
                    i.action = Some(ReclaimAction::Browser {
                        browser: name.into(),
                        path: i.path.clone(),
                        table: String::new(),
                    });
                    items.push(i);
                }
            }
        }
        if !items.is_empty() {
            out.push(thing(
                ThingKind::Browser,
                name,
                &root.to_string_lossy(),
                items.iter().map(|i| i.bytes).sum(),
                items,
            ));
        }
    }
}

/// Explicit, read-only request. Never called by background report generation.
pub fn scan_privacy(t: &ScanTree) -> Vec<Thing> {
    let mut out = Vec::new();
    collect(t, &mut out);
    for (name, root) in roots() {
        if t.find(&root.to_string_lossy()).is_none() || !local(&root) {
            continue;
        }
        let fox = name == "Firefox";
        let mut items = vec![];
        for profile in profiles(&root, fox) {
            if t.find(&profile.to_string_lossy()).is_none() {
                continue;
            }
            for &(file, table) in DBS {
                if fox != table.starts_with("moz_") {
                    continue;
                }
                let p = profile.join(file);
                if file == "Cookies" && profile.join(r"Network\Cookies").exists() {
                    continue;
                }
                if let Ok(records) = count(&p, table) {
                    if records > 0 {
                        let mut i = item(table, &p.to_string_lossy(), 0, Tier::Erase, "");
                        i.records = records;
                        i.id.push_str(&format!(":{table}"));
                        i.action = Some(ReclaimAction::Browser {
                            browser: name.into(),
                            path: i.path.clone(),
                            table: table.into(),
                        });
                        items.push(i)
                    }
                }
            }
        }
        if !items.is_empty() {
            let path = root.to_string_lossy();
            if let Some(x) = out.iter_mut().find(|x| x.path == path) {
                x.items.extend(items);
            } else {
                out.push(thing(ThingKind::Browser, name, &path, 0, items));
            }
        }
    }
    out
}
pub(crate) fn check(name: &str, p: &Path, table: &str) -> Result<()> {
    let processes = apps::processes()?;
    if name == "Opera" {
        ensure!(
            !processes.contains("opera_browser_assistant.exe"),
            "请关闭 Opera 后台助手 / Close Opera background assistant"
        )
    }
    ensure!(
        !ROOTS
            .iter()
            .any(|&(n, exe, _, _)| n == name && processes.contains(exe)),
        "请完全退出 {name}（含后台进程） / Close {name} including background processes"
    );
    ensure!(roots().any(|(n, root)| n == name
        && local(&root)
        && profiles(&root, name == "Firefox").iter().any(|profile| {
            if table.is_empty() {
                cache_roots(profile, name == "Firefox")
                    .iter()
                    .any(|base| CACHE.iter().any(|c| base.join(c) == p))
            } else {
                DBS.iter().any(|(f, t)| *t == table && profile.join(f) == p)
            }
        })));
    Ok(())
}
