use crate::{models::*, tree::*};
use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::PathBuf;
pub struct ReportStore(pub Connection, pub PathBuf);
pub fn today() -> String {
    chrono::Local::now().format("%F").to_string()
}
pub fn base() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("SuckYourDisk")
}
impl ReportStore {
    pub fn open() -> Result<Self> {
        Self::at(base())
    }
    pub fn at(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = INIT.lock().unwrap();
        let db = Connection::open(dir.join("smd.sqlite"))?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS history(id TEXT PRIMARY KEY,stamp INTEGER,cache TEXT);
CREATE TABLE IF NOT EXISTS volume_history(id TEXT,day TEXT,used INTEGER,free INTEGER,PRIMARY KEY(id,day));
CREATE TABLE IF NOT EXISTS thing_history(id TEXT,day TEXT,key TEXT,title TEXT,bytes INTEGER,PRIMARY KEY(id,day,key));
CREATE TABLE IF NOT EXISTS journal(stamp INTEGER,path TEXT,data TEXT);")?;
        for (table, column, ty) in [
            ("thing_history", "kind", "TEXT"),
            ("volume_history", "parts", "TEXT"),
        ] {
            if db.query_row(
                "SELECT count(*) FROM pragma_table_info(?) WHERE name=?",
                params![table, column],
                |r| r.get::<_, i64>(0),
            )? == 0
            {
                db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty}"))?
            }
        }
        Ok(Self(db, dir))
    }
    pub fn save(&self, r: &Report, t: &ScanTree) -> Result<()> {
        let stamp = r.created_at;
        let day = chrono::DateTime::from_timestamp(stamp, 0)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%F")
            .to_string();
        let id = &r.volume_id;
        let key = format!(
            "report-{}",
            id.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
        );
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let temp = format!(
            "{key}.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let key = format!(
            "{temp}-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        struct Pending(Vec<PathBuf>);
        impl Drop for Pending {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let mut pending = Pending(vec![
            self.1.join(format!("{key}.idx")),
            self.1.join(format!("{key}.json")),
        ]);
        let tmp = pending.0[0].clone();
        t.save_to_file(&tmp)?;
        let tmp = pending.0[1].clone();
        std::fs::write(&tmp, serde_json::to_vec(r)?)?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.0,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        use rusqlite::OptionalExtension;
        let prev: Option<String> = tx
            .query_row("SELECT cache FROM history WHERE id=?", [id], |r| r.get(0))
            .optional()?;
        tx.execute(
            "REPLACE INTO history VALUES(?,?,?)",
            params![id, stamp, key],
        )?;
        Self::snapshot_day(&tx, r, &day)?;
        tx.commit()?;
        pending.0.clear();
        if let Some(old) = prev.filter(|x| {
            x.starts_with("report-")
                && x.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                && x != &key
        }) {
            for ext in ["idx", "json"] {
                let _ = std::fs::remove_file(self.1.join(format!("{old}.{ext}")));
            }
        }
        Ok(())
    }
    /// Roll a still-live index into a new local day without rewriting the tree.
    pub fn roll_day(&self, r: &Report, volume: &VolumeInfo) -> Result<()> {
        anyhow::ensure!(r.volume_id == volume.id);
        let day = today();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.0,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM volume_history WHERE id=? AND day=?)",
            params![volume.id, day],
            |row| row.get::<_, bool>(0),
        )? {
            let mut current = r.clone();
            current.volume = volume.clone();
            Self::snapshot_day(&tx, &current, &day)?;
        }
        tx.commit()?;
        Ok(())
    }
    fn snapshot_day(tx: &rusqlite::Transaction, r: &Report, day: &str) -> Result<()> {
        let id = &r.volume_id;
        let mut parts = [0u64; 5];
        let mut entries = vec![];
        let mut roots = std::collections::HashMap::new();
        for x in &r.things {
            let index = match x.kind {
                ThingKind::Project => 0,
                ThingKind::Media => 1,
                ThingKind::DevCache => 2,
                ThingKind::Model => 3,
                ThingKind::AppData => 4,
                _ => continue,
            };
            let p = PathBuf::from(x.path.to_lowercase());
            if !p.as_os_str().is_empty() && x.kind != ThingKind::Media && roots.contains_key(&p) {
                continue;
            }
            if !p.as_os_str().is_empty() && x.kind != ThingKind::Media {
                roots.insert(p.clone(), entries.len());
            }
            entries.push((x, index, p, x.bytes));
        }
        // Charge nested categories to the most specific root.
        for i in 0..entries.len() {
            let (x, _, p, _) = &entries[i];
            let b = x.bytes;
            if let Some(&j) = p
                .ancestors()
                .skip(if entries[i].0.kind == ThingKind::Media {
                    0
                } else {
                    1
                })
                .find_map(|a| roots.get(a))
            {
                entries[j].3 = entries[j].3.saturating_sub(b)
            }
        }
        for (_, k, _, b) in &entries {
            parts[*k] += b
        }
        tx.execute(
            "REPLACE INTO volume_history VALUES(?,?,?,?,?)",
            params![
                id,
                day,
                i64::try_from(r.volume.used)?,
                i64::try_from(r.volume.free)?,
                serde_json::to_string(&parts)?
            ],
        )?;
        tx.execute(
            "DELETE FROM thing_history WHERE id=? AND day=?",
            params![id, day],
        )?;
        for (x, _, _, bytes) in entries {
            tx.execute(
                "REPLACE INTO thing_history VALUES(?,?,?,?,?,?)",
                params![
                    id,
                    day,
                    x.id,
                    x.title,
                    i64::try_from(bytes)?,
                    serde_json::to_string(&x.kind)?
                ],
            )?;
        }
        Ok(())
    }
    pub fn snapshot(&self, id: &str) -> Result<ScanTree> {
        let key: String = self
            .0
            .query_row("SELECT cache FROM history WHERE id=?", [id], |r| r.get(0))?;
        let t = ScanTree::load_from_file(&self.1.join(format!("{key}.idx")))?;
        anyhow::ensure!(t.volume_id == id && !t.nodes.is_empty());
        Ok(t)
    }
    pub fn latest(&self) -> Result<Report> {
        let key: String = self.0.query_row(
            "SELECT cache FROM history ORDER BY stamp DESC,rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_slice(&std::fs::read(
            self.1.join(format!("{key}.json")),
        )?)?)
    }
    pub fn history(&self, id: &str, days: u32) -> Result<Vec<DayPoint>> {
        let mut q=self.0.prepare("SELECT day,used,free,parts FROM volume_history WHERE id=? AND day>=date('now','localtime',?) ORDER BY day")?;
        let rows = q.query_map(
            params![id, format!("-{} days", days.saturating_sub(1))],
            |r| {
                let [project, media, dev_cache, model, app_data] = r
                    .get::<_, Option<String>>(3)?
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or([0; 5]);
                Ok(DayPoint {
                    project,
                    media,
                    dev_cache,
                    model,
                    app_data,
                    day: r.get(0)?,
                    used: r.get::<_, i64>(1)? as u64,
                    free: r.get::<_, i64>(2)? as u64,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn detail(&self, id: &str, day: &str) -> Result<DayDetail> {
        let previous_day: Option<String> = self.0.query_row(
            "SELECT max(day) FROM volume_history WHERE id=? AND day<?",
            params![id, day],
            |r| r.get(0),
        )?;
        self.detail_since(id, day, previous_day)
    }
    pub fn detail_since(
        &self,
        id: &str,
        day: &str,
        previous_day: Option<String>,
    ) -> Result<DayDetail> {
        let mut q=self.0.prepare("WITH changes AS (SELECT key,kind,coalesce(max(title) FILTER(WHERE day=?2),max(title)) title,
coalesce(sum(bytes) FILTER(WHERE day=?2),0) current_bytes,coalesce(sum(bytes) FILTER(WHERE day=?3),0) old,count(*) FILTER(WHERE day=?3)=0 fresh
FROM thing_history WHERE id=?1 AND day IN (?2,?3) AND kind IS NOT NULL GROUP BY key,kind)
SELECT key,kind,title,current_bytes,old,fresh,current_bytes-old FROM changes WHERE current_bytes!=old OR fresh ORDER BY abs(current_bytes-old) DESC,key")?;
        let rows = q.query_map(params![id, day, previous_day], |r| {
            Ok(ThingChange {
                thing_id: r.get(0)?,
                kind: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default(),
                title: r.get(2)?,
                bytes: r.get::<_, i64>(3)? as u64,
                before: r.get::<_, i64>(4)? as u64,
                is_new: r.get(5)?,
                delta: r.get(6)?,
            })
        })?;
        Ok(DayDetail {
            previous_day,
            day: day.into(),
            changes: rows.collect::<rusqlite::Result<_>>()?,
        })
    }
    pub fn journal(&self, p: &str, data: &str) -> Result<()> {
        self.0
            .execute("INSERT INTO journal VALUES(unixepoch(),?,?)", [p, data])?;
        Ok(())
    }
}

#[test]
fn concurrent_snapshots() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("wal-{}", std::process::id()));
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::create_dir(&dir).unwrap();
    std::thread::scope(|s| {
        for id in ["a", "b", "a", "b"] {
            let dir = dir.clone();
            s.spawn(move || {
                let db = ReportStore::at(dir).unwrap();
                assert_eq!(
                    db.0.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                        .unwrap(),
                    "wal"
                );
                let mut t = ScanTree::default();
                t.volume_id = id.into();
                t.add(SmNode::default(), None);
                let r = Report {
                    volume_id: id.into(),
                    created_at: chrono::Utc::now().timestamp(),
                    ..Default::default()
                };
                db.save(&r, &t).unwrap();
            });
        }
    });
    let db = ReportStore::at(dir.clone()).unwrap();
    for id in ["a", "b"] {
        assert_eq!(db.snapshot(id).unwrap().volume_id, id)
    }
    drop(db);
    assert!(!dir.read_dir().unwrap().any(|e| e
        .unwrap()
        .path()
        .extension()
        .is_some_and(|s| s == "tmp")));
    std::fs::remove_dir_all(dir).unwrap();
}
