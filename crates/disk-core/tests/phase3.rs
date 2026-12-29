use disk_core::{
    models::*,
    recognizers::{browsers, media_frames, report, Planner},
    store::ReportStore,
    tree::*,
    updater::*,
};
use rusqlite::Connection;
use std::{collections::HashSet, fs, path::PathBuf};
struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!(
                "phase3-{name}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap()
            ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self
            .0
            .starts_with(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-output")));
        fs::remove_dir_all(&self.0).unwrap()
    }
}
#[test]
fn privacy() {
    let d = Fixture::new("privacy #1");
    let login = d.0.join("Login Data");
    Connection::open(&login)
        .unwrap()
        .execute_batch("CREATE TABLE logins(password BLOB); INSERT INTO logins VALUES(x'1234');")
        .unwrap();
    let original = fs::read(&login).unwrap();
    for (file, table) in [
        ("History", "urls"),
        ("Cookies", "cookies"),
        ("Web Data", "autofill"),
        ("formhistory.sqlite", "moz_formhistory"),
    ] {
        let p = d.0.join(file);
        let db = Connection::open(&p).unwrap();
        db.execute_batch(&format!("CREATE TABLE {table}(x);INSERT INTO {table} VALUES(1),(2); CREATE TABLE credit_cards(x);INSERT INTO credit_cards VALUES(42);CREATE TABLE autofill_profiles(x);INSERT INTO autofill_profiles VALUES(7)")).unwrap();
        let before = fs::read(&p).unwrap();
        assert_eq!(browsers::count(&p, table).unwrap(), 2);
        assert_eq!(before, fs::read(&p).unwrap());
        db.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert!(browsers::erase(&p, table).is_err());
        db.execute_batch("ROLLBACK").unwrap();
        for protected in ["credit_cards", "autofill_profiles"] {
            assert!(browsers::count(&p, protected).is_err());
            assert!(browsers::erase(&p, protected).is_err());
        }
        browsers::erase(&p, table).unwrap();
        assert_eq!(browsers::count(&p, table).unwrap(), 0);
        assert_eq!(
            db.query_row(
                "SELECT a.x+b.x FROM credit_cards a, autofill_profiles b",
                [],
                |r| r.get::<_, i32>(0)
            )
            .unwrap(),
            49
        )
    }
    assert!(browsers::count(&login, "logins").is_err());
    assert!(browsers::erase(&login, "logins").is_err());
    assert_eq!(original, fs::read(login).unwrap())
}
fn atom(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    [
        &((8 + payload.len()) as u32).to_be_bytes()[..],
        tag,
        payload,
    ]
    .concat()
}
fn movie(count: u32) -> Vec<u8> {
    let mut h = vec![0; 100];
    h[12..16].copy_from_slice(&24u32.to_be_bytes());
    h[16..20].copy_from_slice(&24u32.to_be_bytes());
    let stts = atom(
        b"stts",
        &[0u32, 1, count, 1]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>(),
    );
    let minf = atom(b"minf", &atom(b"stbl", &stts));
    let mdia = atom(
        b"mdia",
        &[
            atom(b"mdhd", &h[..24]),
            atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
            minf,
        ]
        .concat(),
    );
    [
        atom(b"ftyp", b"isom\0\0\0\0isom"),
        atom(b"moov", &[atom(b"mvhd", &h), atom(b"trak", &mdia)].concat()),
    ]
    .concat()
}
#[test]
fn frames() {
    let d = Fixture::new("frames");
    let mut b = vec![];
    {
        let enc = png::Encoder::new(&mut b, 1, 1);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[13]).unwrap()
    }
    for n in 1..=24 {
        fs::write(d.0.join(format!("render{n:03}.png")), &b).unwrap()
    }
    let scan = || media_frames::scan(&d.0);
    assert_eq!(scan()[0].items[0].tier, Tier::Yours);
    fs::write(d.0.join("done.mp4"), movie(28)).unwrap();
    assert!(!scan()[0].items[0].preselected);
    fs::write(d.0.join("done.mp4"), movie(24)).unwrap();
    let i = &scan()[0].items[0];
    assert!(i.preselected && i.reason.contains("done.mp4"));
    assert_eq!(i.tier, Tier::Regenerable);
    let camera = d.0.join("camera");
    fs::create_dir(&camera).unwrap();
    let exif=b"Exif\0\0II*\0\x08\0\0\0\x02\0\x0f\x01\x02\0\x04\0\0\0ABC\0\x10\x01\x02\0\x04\0\0\0XYZ\0\0\0\0\0";
    let jpeg = [
        &b"\xff\xd8\xff\xe1"[..],
        &((exif.len() + 2) as u16).to_be_bytes(),
        exif,
        b"\xff\xc0\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0\xff\xda\0\x08\x01\x01\0\0\x3f\0\xff\xd9",
    ]
    .concat();
    for n in 0..24 {
        fs::write(camera.join(format!("IMG{n}.jpg")), &jpeg).unwrap()
    }
    assert!(media_frames::scan(&camera).is_empty())
}
#[test]
fn installed_apps() {
    let mut t = ScanTree::default();
    let root = std::env::var("SystemDrive").unwrap() + "\\";
    t.add(
        SmNode {
            name: root,
            dir: true,
            ..Default::default()
        },
        None,
    );
    t.add(
        SmNode {
            name: "Windows".into(),
            dir: true,
            ..Default::default()
        },
        Some(0),
    );
    let r = report(&t, VolumeInfo::default());
    let apps: Vec<_> = r
        .things
        .into_iter()
        .filter(|x| x.kind == ThingKind::App)
        .collect();
    assert!(!apps.is_empty());
    let bulk = Planner::bulk_items(&apps);
    for x in apps {
        assert_eq!(x.items.len(), 2);
        for i in x.items {
            assert!(!i.preselected);
            if let Some(a) = i.action {
                let ReclaimAction::Application {
                    paths, uninstall, ..
                } = a
                else {
                    panic!("Unsafe deletion")
                };
                assert!(paths
                    .iter()
                    .all(|p| !p.to_lowercase().contains("program files")));
                if uninstall {
                    assert_eq!(i.tier, Tier::Yours);
                    assert_eq!(i.app, "uninstall");
                    assert!(!bulk.contains(&i.id))
                } else {
                    assert_eq!(i.tier, Tier::Regenerable)
                }
            }
        }
    }
    assert!(disk_core::reclaim::guards::Guards::check(r"C:\Program Files").is_err())
}
#[test]
fn timeline() {
    let d = Fixture::new("history");
    let db = ReportStore::at(d.0.clone()).unwrap();
    let mut r = DemoData::report();
    let t = ScanTree::default();
    let now = chrono::Utc::now().timestamp();
    r.created_at = now - 3 * 86400;
    db.save(&r, &t).unwrap();
    r.created_at = now;
    r.things[0].bytes += 500;
    r.things[1].bytes -= 100;
    r.things[2].id = "fresh".into();
    db.save(&r, &t).unwrap();
    db.save(&r, &t).unwrap();
    let days = db.history("demo", 7).unwrap();
    assert_eq!(days.len(), 2);
    let last = &days[1];
    assert_eq!(last.project, days[0].project + 500);
    assert_eq!(last.media + 100, days[0].media);
    assert!(last.model > 0 && last.app_data > 0 && last.dev_cache > 0);
    let detail = db.detail("demo", &last.day).unwrap();
    assert_eq!(detail.previous_day.as_ref(), Some(&days[0].day));
    let c = detail.changes;
    assert_eq!(c.len(), 4);
    assert_eq!(c[2].delta, 500);
    assert_eq!(c[3].delta, -100);
    assert_eq!(c[3].before, c[3].bytes + 100);
    assert!(c
        .iter()
        .any(|i| i.thing_id == "fresh" && i.is_new && i.before == 0));
    assert!(c.iter().any(|i| i.bytes == 0 && i.delta < 0))
}
#[test]
fn updates() {
    assert!(is_newer("1.9.0", "v1.10.0"));
    assert!(is_newer("v1.0.0-rc.2", "1.0.0"));
    assert!(!is_newer("1.0.0", "1.0.0+test"));
    assert!(!is_newer("1.1.0", "v1.1.0-beta"));
    assert!(!is_newer("1.0.0", "bad"));
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(verify_sha256(b"abc", digest));
    assert!(!verify_sha256(b"abcd", digest))
}
#[test]
fn independent_tables() {
    let mut x = Thing::default();
    for table in ["urls", "downloads"] {
        x.items.push(ReclaimItem {
            id: table.into(),
            path: "History".into(),
            tier: Tier::Erase,
            action: Some(ReclaimAction::Browser {
                browser: "Chrome".into(),
                path: "History".into(),
                table: table.into(),
            }),
            ..Default::default()
        })
    }
    assert!(Planner::bulk_items(&[x.clone()]).is_empty());
    assert_eq!(
        Planner::plan(&[x], &HashSet::from(["urls".into(), "downloads".into()]))
            .items
            .len(),
        2
    )
}
#[test]
fn firefox_bookmarks_and_triggers() {
    let d = Fixture::new("firefox");
    let p = d.0.join("places.sqlite");
    let db = Connection::open(&p).unwrap();
    db.execute_batch("CREATE TABLE moz_places(id);INSERT INTO moz_places VALUES(1),(2);CREATE TABLE moz_bookmarks(fk);INSERT INTO moz_bookmarks VALUES(2);CREATE TABLE moz_historyvisits(id);INSERT INTO moz_historyvisits VALUES(1);CREATE TRIGGER unsafe_delete AFTER DELETE ON moz_places BEGIN DELETE FROM moz_bookmarks; END;").unwrap();
    assert!(browsers::erase(&p, "moz_places").is_err());
    assert_eq!(browsers::count(&p, "moz_places").unwrap(), 2);
    db.execute_batch("DROP TRIGGER unsafe_delete").unwrap();
    browsers::erase(&p, "moz_places").unwrap();
    assert_eq!(browsers::count(&p, "moz_places").unwrap(), 1);
    assert_eq!(
        db.query_row(
            "SELECT id FROM moz_places JOIN moz_bookmarks ON fk=id",
            [],
            |r| r.get::<_, i32>(0)
        )
        .unwrap(),
        2
    )
}
#[test]
fn snapshot_process_names() {
    let names = disk_core::recognizers::apps::processes().unwrap();
    let exe = std::env::current_exe().unwrap();
    assert!(names.contains(&exe.file_name().unwrap().to_string_lossy().to_lowercase()));
    assert!(names.iter().all(|name| !name.contains(['/', '\\'])));
}
#[test]
fn profile_discovery() {
    if std::env::var_os("SMD_TEST_PROFILES").is_none() {
        let d = Fixture::new("profiles");
        let chrome = d.0.join(r"Google\Chrome\User Data");
        fs::create_dir_all(chrome.join(r"Profile 3\Cache")).unwrap();
        fs::write(
            chrome.join("Local State"),
            r#"{"profile":{"info_cache":{"Profile 3":{},"..":{}}}}"#,
        )
        .unwrap();
        fs::write(chrome.join(r"Profile 3\Cache\sample"), b"content").unwrap();
        Connection::open(chrome.join(r"Profile 3\History")).unwrap().execute_batch("CREATE TABLE urls(x);INSERT INTO urls VALUES(1);CREATE TABLE downloads(x);INSERT INTO downloads VALUES(1),(2);").unwrap();
        let fox = d.0.join(r"Mozilla\Firefox");
        fs::create_dir_all(fox.join(r"Profiles\work")).unwrap();
        fs::write(
            fox.join("profiles.ini"),
            "[Profile0]\nIsRelative=1\nPath=Profiles/work\n",
        )
        .unwrap();
        Connection::open(fox.join(r"Profiles\work\cookies.sqlite"))
            .unwrap()
            .execute_batch("CREATE TABLE moz_cookies(x);INSERT INTO moz_cookies VALUES(1)")
            .unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "profile_discovery"])
            .env("SMD_TEST_PROFILES", "1")
            .env("LOCALAPPDATA", &d.0)
            .env("APPDATA", &d.0)
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    let root = std::env::var("LOCALAPPDATA").unwrap();
    let t = disk_core::scanner::walker::scan(&root, "test", &Default::default(), &|_, _| {}, &[])
        .unwrap();
    let r = report(&t, VolumeInfo::default());
    let browsers: Vec<_> = r
        .things
        .into_iter()
        .filter(|x| x.kind == ThingKind::Browser)
        .collect();
    assert_eq!(browsers.len(), 1);
    assert_eq!(browsers[0].items.len(), 1);
    let cache = &browsers[0].items[0];
    assert_eq!(cache.label, "Cache");
    assert_eq!(cache.tier, Tier::Regenerable);
    assert_eq!(cache.records, 0);
    assert_eq!(browsers[0].bytes, t.size(t.find(&cache.path).unwrap()));
    // The same cache must still be visible with the whole profile offline.
    let chrome = PathBuf::from(&root).join(r"Google\Chrome\User Data");
    let offline = chrome.with_file_name("offline");
    fs::rename(&chrome, &offline).unwrap();
    let cached = report(&t, VolumeInfo::default());
    fs::rename(&offline, &chrome).unwrap();
    assert_eq!(
        cached
            .things
            .iter()
            .find(|x| x.kind == ThingKind::Browser)
            .unwrap(),
        &browsers[0]
    );
    let browsers = browsers::scan_privacy(&t);
    assert_eq!(browsers.len(), 2);
    assert_eq!(Planner::bulk_items(&browsers).len(), 1);
    assert_eq!(
        browsers
            .iter()
            .flat_map(|x| &x.items)
            .map(|i| i.records)
            .sum::<u64>(),
        4
    );
    assert!(browsers
        .iter()
        .flat_map(|x| &x.items)
        .all(|i| !i.preselected && (i.tier == Tier::Erase || i.tier == Tier::Regenerable)))
}
#[test]
fn old_schema_and_nested_categories() {
    let d = Fixture::new("migration");
    Connection::open(d.0.join("smd.sqlite")).unwrap().execute_batch("CREATE TABLE volume_history(id TEXT,day TEXT,used INTEGER,free INTEGER,PRIMARY KEY(id,day));CREATE TABLE thing_history(id TEXT,day TEXT,key TEXT,title TEXT,bytes INTEGER,PRIMARY KEY(id,day,key))").unwrap();
    let db = ReportStore::at(d.0.clone()).unwrap();
    let mut r = DemoData::report();
    r.created_at = chrono::Utc::now().timestamp();
    r.things[1].path = format!(r"{}\frames", r.things[0].path);
    db.save(&r, &ScanTree::default()).unwrap();
    let day = &db.history("demo", 7).unwrap()[0];
    assert_eq!(day.project + day.media, r.things[0].bytes)
}
#[test]
fn roll_forward() {
    let d = Fixture::new("roll");
    let db = ReportStore::at(d.0.clone()).unwrap();
    let mut r = DemoData::report();
    r.created_at = chrono::Utc::now().timestamp() - 86400;
    db.save(&r, &ScanTree::default()).unwrap();
    let mut v = r.volume.clone();
    v.free = 567;
    db.roll_day(&r, &v).unwrap();
    v.free = 456;
    db.roll_day(&r, &v).unwrap();
    let days = db.history("demo", 3).unwrap();
    assert_eq!(days.len(), 2);
    assert_eq!(days[1].free, 567);
    assert_eq!(days[0].project, days[1].project)
}

#[test]
fn uninstall_strings_with_spaces() {
    use disk_core::recognizers::apps::split_command;
    let d = Fixture::new("uninstall");
    let folder = d.0.join(r"Program Files\My App");
    fs::create_dir_all(&folder).unwrap();
    let exe = folder.join("uninst.EXE").display().to_string();
    assert!(split_command(&format!("{exe} /S")).is_none());
    fs::write(&exe, b"fixture").unwrap();
    for raw in [format!("{exe} /S"), format!(r#""{exe}" /S"#)] {
        assert_eq!(split_command(&raw), Some((exe.clone(), "/S".into())));
    }
    assert!(split_command(r#""C:\broken.exe /S"#).is_none());
    assert!(split_command(r#""C:\Windows\System32\cmd.exe" /c bad"#).is_none());
}
