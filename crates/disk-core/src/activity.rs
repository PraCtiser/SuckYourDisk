use crate::scanner::walker::local;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
#[derive(Default)]
pub struct ActivityIndex(HashMap<String, (i64, String)>);
pub fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_default()
}
pub fn modified(p: &Path) -> i64 {
    fs::symlink_metadata(p)
        .and_then(|m| m.modified())
        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp())
        .unwrap_or_default()
}
impl ActivityIndex {
    pub fn parse(&mut self, text: &str, time: i64, source: &str) {
        for line in text.lines() {
            let s = line.replace("\\\\", "\\").replace('/', "\\").to_lowercase();
            for (i, _) in s.match_indices(":\\") {
                if i > 0 && s.as_bytes()[i - 1].is_ascii_alphabetic() {
                    let path = s[i - 1..]
                        .split(['"', '\'', ';', '|'])
                        .next()
                        .unwrap()
                        .trim();
                    for p in Path::new(path).ancestors().take(16) {
                        self.record(&p.to_string_lossy(), time, source)
                    }
                }
            }
        }
    }
    pub fn load() -> Self {
        Self::read(None)
    }
    fn read(mut cache: Option<&mut ActivityCache>) -> Self {
        let h = home();
        let app = std::env::var("APPDATA").unwrap_or_default();
        let mut a = Self::default();
        for (base, rel, src) in [
            (&h, r".claude\projects", "Claude"),
            (&h, r".codex\sessions", "Codex"),
            (&h, r".pi\agent\sessions", "pi"),
            (&h, ".bash_history", "Bash"),
            (
                &app,
                r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt",
                "PowerShell",
            ),
            (&app, r"Microsoft\Windows\Recent", "Recent"),
        ] {
            let root = Path::new(base).join(rel);
            if !local(&root) {
                continue;
            }
            for e in walkdir::WalkDir::new(root)
                .into_iter()
                .filter_entry(|e| local(e.path()))
                .flatten()
                .filter(|e| e.file_type().is_file())
            {
                let p = e.path();
                let t = modified(p);
                a.add_file(
                    p,
                    t,
                    src,
                    chrono::Utc::now().timestamp(),
                    cache.as_deref_mut(),
                );
            }
        }
        a
    }
    fn add_file(
        &mut self,
        p: &Path,
        t: i64,
        src: &str,
        now: i64,
        cache: Option<&mut ActivityCache>,
    ) {
        if t < now - 2592000 {
            return;
        }
        let Ok(mut f) = fs::File::open(p) else { return };
        let mut b = vec![];
        let mut ok = (&mut f).take(32768).read_to_end(&mut b).is_ok();
        let head = b.len();
        if f.seek(SeekFrom::End(-65536)).is_ok() {
            ok &= f.take(65536).read_to_end(&mut b).is_ok();
        }
        let Some(cache) = cache.filter(|_| ok) else {
            self.decode(&b, head, t, src);
            return;
        };
        // Only decoding is reusable. Re-evaluate eligibility, timestamps and
        // traversal order on every report, including ties between sources.
        use sha2::{Digest, Sha256};
        let key: [u8; 32] = Sha256::new()
            .chain_update([u8::from(src == "Recent")])
            .chain_update(head.to_le_bytes())
            .chain_update(&b)
            .finalize()
            .into();
        if let Some(paths) = cache.paths.get(&key) {
            for path in paths.iter() {
                self.record(path, t, src)
            }
            return;
        }
        let mut part = Self::default();
        part.decode(&b, head, t, src);
        let paths: Box<[_]> = part
            .0
            .into_keys()
            .filter(|path| cache.projects.contains(path))
            .collect();
        for path in paths.iter() {
            self.record(path, t, src)
        }
        let cost = 128
            + paths
                .iter()
                .map(|p| size_of::<String>() + p.capacity())
                .sum::<usize>();
        if cache.bytes + cost <= 1024 * 1024 {
            cache.bytes += cost;
            cache.paths.insert(key, paths);
        }
    }
    fn record(&mut self, path: &str, t: i64, src: &str) {
        let e = self.0.entry(path.into()).or_default();
        if t > e.0 {
            *e = (t, src.into())
        }
    }
    fn decode(&mut self, b: &[u8], head: usize, t: i64, src: &str) {
        if src == "Recent" {
            let w: Vec<_> = b[..head]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            self.parse(&String::from_utf16_lossy(&w).replace('\0', "\n"), t, src)
        }
        self.parse(&String::from_utf8_lossy(b).replace('\0', "\n"), t, src)
    }
    pub fn get(&self, path: &str, t: i64) -> (i64, String) {
        self.0
            .get(&path.to_lowercase())
            .filter(|e| e.0 > t)
            .cloned()
            .unwrap_or((t, "mtime".into()))
    }
}
/// Owned by one live listener. Retain decoded paths, never raw session text.
#[derive(Default)]
pub struct ActivityCache {
    projects: HashSet<String>,
    paths: HashMap<[u8; 32], Box<[String]>>,
    bytes: usize,
}
impl ActivityCache {
    /// Only project::collect queries the index. Changing the set of queries
    /// invalidates even negative matches, including newly discovered projects.
    fn set_projects(&mut self, projects: HashSet<String>) {
        if self.projects != projects {
            self.projects = projects;
            self.paths.clear();
            self.bytes = 0;
        }
    }
    pub fn load_for_tree(&mut self, tree: &crate::tree::ScanTree) -> ActivityIndex {
        let projects = tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| crate::recognizers::is_project(n))
            .map(|(i, _)| tree.path(i).to_lowercase())
            .collect();
        self.set_projects(projects);
        ActivityIndex::read(Some(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{recognizers::report_with_activity, tree::*};

    #[test]
    fn activity_cache_matches_reload() {
        let dir = std::env::temp_dir().join(format!("disk-activity-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("history");
        let mut tree = ScanTree::default();
        tree.add(
            SmNode {
                name: r"C:\work".into(),
                dir: true,
                marks: SM_M_GIT | SM_M_CARGO,
                modified: 1,
                ..Default::default()
            },
            None,
        );
        tree.add(
            SmNode {
                name: "target".into(),
                dir: true,
                bytes: 100,
                ..Default::default()
            },
            Some(0),
        );
        let mut cache = ActivityCache::default();
        cache.set_projects(HashSet::from([r"c:\work".into()]));
        let time = chrono::Utc::now().timestamp();
        let check =
            |cache: &mut ActivityCache, source: &str, stamp: i64, now: i64, expected: &str| {
                let read = |cache: Option<&mut ActivityCache>| {
                    let mut a = ActivityIndex::default();
                    a.add_file(&file, stamp, source, now, cache);
                    a
                };
                let hot = read(Some(cache));
                let cold = read(None);
                assert_eq!(hot.get(r"C:\work", 1), cold.get(r"C:\work", 1));
                assert_eq!(hot.get(r"C:\work", 1).1, expected);
                let report = |a| {
                    let mut r = report_with_activity(&tree, Default::default(), || a);
                    r.created_at = 0;
                    assert!(r.things.iter().any(|x| x.activity_source == expected));
                    serde_json::to_value(r).unwrap()
                };
                assert_eq!(report(hot), report(cold));
            };
        fs::write(&file, r"C:\work").unwrap();
        check(&mut cache, "Codex", time, time, "Codex");
        use std::os::windows::fs::OpenOptionsExt;
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        check(&mut cache, "Codex", time, time, "mtime");
        drop(lock);
        check(&mut cache, "Bash", time - 1, time, "Bash");
        assert_eq!(cache.paths.len(), 1);
        cache.set_projects(HashSet::new());
        assert!(cache.paths.is_empty());
        cache.set_projects(HashSet::from([r"c:\work".into()]));
        check(&mut cache, "Codex", time, time + 2592000, "Codex");
        check(&mut cache, "Codex", time, time + 2592001, "mtime");
        fs::write(&file, r"C:\else").unwrap();
        check(&mut cache, "Codex", time, time, "mtime");
        fs::remove_file(&file).unwrap();
        check(&mut cache, "Codex", time, time, "mtime");
        let bytes: Vec<_> = r"C:\work"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(&file, bytes).unwrap();
        check(&mut cache, "Recent", time, time, "Recent");
        check(&mut cache, "Bash", time, time, "mtime");
        let mut tail = vec![0; 100000];
        tail.extend_from_slice(br"C:\work");
        fs::write(&file, &tail).unwrap();
        check(&mut cache, "pi", time, time, "pi");
        tail.pop();
        fs::write(&file, &tail).unwrap();
        check(&mut cache, "pi", time, time, "mtime");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_project_skips_activity() {
        let mut tree = ScanTree::default();
        tree.add(
            SmNode {
                name: r"C:\docs".into(),
                dir: true,
                ..Default::default()
            },
            None,
        );
        report_with_activity(&tree, Default::default(), || {
            panic!("unexpected activity read")
        });
    }
}
