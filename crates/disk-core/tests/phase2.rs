use disk_core::{
    helper_proto::*,
    live::usn::*,
    models::*,
    recognizers::Planner,
    scanner::{self, walker::CancelToken},
    store::ReportStore,
    tree::*,
    volume,
};
use std::{fs, path::PathBuf};
struct Fixture(PathBuf);
impl Fixture {
    fn new(key: &str) -> Self {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!("phase2-{key}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn root(&self) -> &str {
        self.0.to_str().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}
#[test]
fn real_hardlinks() {
    let d = Fixture::new("links");
    let a = d.0.join("uv");
    let b = d.0.join(".venv");
    let size = 15613;
    fs::write(&a, vec![9; size]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    let items = [a, b]
        .into_iter()
        .map(|p| {
            let path = p.to_str().unwrap().to_owned();
            ReclaimItem {
                id: p.file_name().unwrap().to_str().unwrap().into(),
                path: path.clone(),
                action: Some(ReclaimAction::Delete { path }),
                tier: Tier::Regenerable,
                bytes: size as _,
                estimate: size as _,
                ..Default::default()
            }
        })
        .collect();
    let things = [Thing {
        items,
        ..Default::default()
    }];
    let one = Planner::plan(&things, &["uv".to_owned()].into());
    assert_eq!(one.estimate, 0);
    assert!(one.items[0].warnings[0].contains("15613"));
    let all = Planner::plan(&things, &["uv".to_owned(), ".venv".to_owned()].into());
    assert_eq!(all.estimate, size as u64);
    assert!(all.items.iter().all(|i| i.warnings.is_empty()))
}
#[test]
fn pipe_loopback() {
    use std::{os::windows::io::FromRawHandle, ptr::null_mut};
    use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::Pipes::*};
    let name = format!(r"\\.\pipe\SuckYourDiskTest{}", std::process::id());
    let (tx, rx) = std::sync::mpsc::channel();
    let server = name.clone();
    let thread = std::thread::spawn(move || unsafe {
        let h = CreateNamedPipeW(
            volume::wide(&server).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            null_mut(),
        );
        assert_ne!(h, INVALID_HANDLE_VALUE);
        let mut f = fs::File::from_raw_handle(h);
        tx.send(()).unwrap();
        assert!(ConnectNamedPipe(h, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED);
        let r: Request = receive(&mut f, 4096).unwrap();
        assert_eq!(r, Request::Ping);
        send(&mut f, &dispatch(r, &CancelToken::default()).unwrap()).unwrap();
        FlushFileBuffers(h);
    });
    rx.recv().unwrap();
    assert!(matches!(
        HelperClient::connect(&name, Request::Ping).unwrap(),
        Response::Pong
    ));
    thread.join().unwrap();
    let request = Request::ReadUsn {
        mount_point: "D:\\".into(),
        journal_id: u64::MAX,
        start_usn: 42,
    };
    let mut data = vec![];
    send(&mut data, &request).unwrap();
    assert_eq!(
        receive::<Request>(&mut data.as_slice(), 4096).unwrap(),
        request
    );
    assert!(receive::<Request>(&mut data.as_slice(), 4).is_err());
    assert!(dispatch(Request::PrivilegedAction, &CancelToken::default()).is_err());
    assert!(Volume::open(r"\\.\PhysicalDrive0").is_err())
}
#[test]
fn checkpoint_rejects_reset_and_wrap() {
    let d = Fixture::new("journal");
    let db = ReportStore::at(d.0.clone()).unwrap();
    let mut r = DemoData::report();
    let c = Cursor {
        usn_journal_id: u64::MAX,
        next_usn: 100,
    };
    r.engine = Engine::MftHelper;
    let mut t = ScanTree {
        volume_id: r.volume_id.clone(),
        engine: r.engine,
        journal: Some(c),
        ..Default::default()
    };
    t.add(
        SmNode {
            name: r.root.clone(),
            dir: true,
            ..Default::default()
        },
        None,
    );
    db.save(&r, &t).unwrap();
    let stored = db.snapshot(&r.volume_id).unwrap();
    assert_eq!(stored.journal, Some(c));
    assert_eq!(stored.engine, r.engine);
    let mut j = Journal {
        cursor: c,
        first: 20,
    };
    assert!(j.accepts(c));
    j.cursor.usn_journal_id = 7;
    assert!(!j.accepts(c));
    j.cursor = c;
    j.first = 101;
    assert!(!j.accepts(c))
}
#[test]
fn fallback_and_frn_parity() {
    let d = Fixture::new("walk");
    fs::create_dir_all(d.0.join("target/pkg")).unwrap();
    fs::write(d.0.join("target/pkg/out"), b"12345").unwrap();
    fs::write(d.0.join("Cargo.toml"), b"123").unwrap();
    let v = volume::current(d.root()).unwrap();
    let c = CancelToken::default();
    let walker = scanner::scan_best(d.root(), &v.id, &c, &|_, _| {}).unwrap();
    assert_eq!(walker.engine, Engine::Walker);
    let index = scanner::mft::Index {
        cursor: None,
        dirs: vec![(8, 7, "pkg".into(), 16), (7, 5, "target".into(), 16)],
    };
    let m = scanner::mft::build(d.root(), &v.id, index, &c, &|_, _| {}).unwrap();
    assert_eq!(m.size(0), 8);
    assert_eq!(walker.size(0), m.size(0));
    assert_eq!(walker.nodes.len(), m.nodes.len());
    assert_eq!(walker.nodes[0].marks, m.nodes[0].marks);
    assert_eq!(m.nodes[1].flags, SM_F_COLLAPSED)
}

#[test]
fn replay_only_dirty_dirs_then_rescan_on_journal_change() {
    let d = Fixture::new("delta");
    let root = d.root();
    let cancel = CancelToken::default();
    let id = volume::current(root).unwrap().id;
    for dir in ["first", "second"] {
        fs::create_dir(d.0.join(dir)).unwrap()
    }
    let mut t = scanner::scan_best(root, &id, &cancel, &|_, _| {}).unwrap();
    let c = Cursor {
        usn_journal_id: 4,
        next_usn: 101,
    };
    t.journal = Some(c);
    fs::write(d.0.join("first/a"), b"abc").unwrap();
    fs::write(d.0.join("second/b"), b"def").unwrap();
    apply_delta(
        &mut t,
        &cancel,
        Changes {
            cursor: Cursor { next_usn: 103, ..c },
            dirs: vec!["first".into()],
        },
    )
    .unwrap();
    assert_eq!(t.size(0), 3);
    assert_eq!(t.journal.unwrap().next_usn, 103);
    let t = scanner::resume_or_scan(Some(t), root, &id, &cancel, &|_, _| {}, |t, cancel| {
        apply_delta(
            t,
            cancel,
            Changes {
                cursor: Cursor {
                    usn_journal_id: 5,
                    next_usn: 104,
                },
                dirs: vec![],
            },
        )
    })
    .unwrap();
    assert_eq!(t.size(0), 6);
    assert_eq!(t.engine, Engine::Walker);
    assert!(t.journal.is_none());
}
#[test]
fn ntfs_volume_permission_probe() {
    let v = volume::current(env!("CARGO_MANIFEST_DIR")).unwrap();
    if v.fs_type == "NTFS" && Volume::open(&v.mount_point).is_err() {
        if HelperClient::status()["running"] == false {
            assert!(
                scanner::try_mft(&v.mount_point, &v.id, &Default::default(), &|_, _| {}).is_err()
            )
        }
        let d = Fixture::new("no-admin");
        fs::write(d.0.join("test"), b"test").unwrap();
        let t = scanner::scan_best(d.root(), &v.id, &Default::default(), &|_, _| {}).unwrap();
        assert_eq!(t.engine, Engine::Walker);
        assert_eq!(t.size(0), 4);
    }
}

#[test]
fn same_name_replacement_replays_new_identity() {
    let d = Fixture::new("identity");
    let sub = d.0.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("a"), b"123").unwrap();
    let c = CancelToken::default();
    let run = || scanner::walker::scan(d.root(), "fixture", &c, &|_, _| {}, &[]).unwrap();
    let mut t = run();
    fs::rename(&sub, d.0.join("old")).unwrap();
    fs::create_dir(&sub).unwrap();
    let cursor = Cursor {
        usn_journal_id: 11,
        next_usn: 8,
    };
    t.journal = Some(cursor);
    apply_delta(
        &mut t,
        &c,
        Changes {
            cursor,
            dirs: vec![String::new()],
        },
    )
    .unwrap();
    assert_eq!(t.size(0), run().size(0));
    assert_eq!(t.size(t.find(sub.to_str().unwrap()).unwrap()), 0);
}

#[test]
fn snapshot_rollback_preserves_previous_generation() {
    let d = Fixture::new("rollback");
    let db = ReportStore::at(d.0.clone()).unwrap();
    let mut t = ScanTree {
        volume_id: "test".into(),
        ..Default::default()
    };
    t.add(SmNode::default(), None);
    let mut r = Report {
        volume_id: "test".into(),
        created_at: 123,
        ..Default::default()
    };
    db.save(&r, &t).unwrap();
    db.0.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON history BEGIN SELECT RAISE(ABORT,'fault'); END;",
    )
    .unwrap();
    t.nodes[0].bytes = 7;
    r.scanned_bytes = 7;
    assert!(db.save(&r, &t).is_err());
    assert_eq!(db.snapshot("test").unwrap().size(0), 0);
    assert_eq!(db.latest().unwrap().scanned_bytes, 0);
    assert_eq!(
        d.0.read_dir()
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "idx" || x == "json"))
            .count(),
        2
    );
}
#[test]
fn logical_paths_include_links_and_unicode() {
    let d = Fixture::new("links-paths");
    let p = d.0.join("a");
    fs::write(&p, vec![1; 1048576]).unwrap();
    fs::hard_link(&p, d.0.join("\u{6587}\u{1f4c1}")).unwrap();
    let t =
        scanner::walker::scan(d.root(), "fixture", &Default::default(), &|_, _| {}, &[]).unwrap();
    assert_eq!(t.nodes[0].logical, 2097152);
    assert_eq!(t.nodes[0].files, 2);
}
#[test]
fn precancelled_helper_never_connects() {
    let c = CancelToken::default();
    c.stop();
    let err =
        HelperClient::cancellable(r"\\.\pipe\syd-not-running", Request::Ping, &c).unwrap_err();
    assert!(err.to_string().contains("Cancelled"));
}

#[test]
fn helper_interrupts_pending_read() {
    use std::{
        os::windows::io::FromRawHandle,
        ptr::null_mut,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::Pipes::*};
    let name = format!(r"\\.\pipe\syd-cancel-{}", std::process::id());
    let (ready, wait) = std::sync::mpsc::channel();
    let (release, done) = std::sync::mpsc::channel();
    let token = CancelToken::default();
    std::thread::scope(|s| {
        let name = &name;
        let token = &token;
        let server = s.spawn(move || unsafe {
            let h = CreateNamedPipeW(
                volume::wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                null_mut(),
            );
            assert_ne!(h, INVALID_HANDLE_VALUE);
            let mut f = fs::File::from_raw_handle(h);
            ready.send(()).unwrap();
            assert!(ConnectNamedPipe(h, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED);
            let _: Request = receive(&mut f, 4096).unwrap();
            token.stop();
            let _ = done.recv_timeout(Duration::from_secs(3));
        });
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        let start = Instant::now();
        assert!(HelperClient::cancellable(name, Request::Ping, token).is_err());
        assert!(start.elapsed() < Duration::from_millis(1500));
        release.send(()).unwrap();
        server.join().unwrap();
    });
}

#[test]
fn rdcw_same_name_replacement_matches_full_scan() {
    use std::{
        sync::{Arc, RwLock},
        time::Duration,
    };
    let d = Fixture::new("rdcw-replacement");
    let sub = d.0.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("a"), b"123").unwrap();
    let run = || {
        scanner::walker::scan(d.root(), "fixture", &Default::default(), &|_, _| {}, &[]).unwrap()
    };
    let tree = Arc::new(RwLock::new(run()));
    let token = CancelToken::default();
    let cancel = token.clone();
    let watched = tree.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = std::thread::spawn(move || {
        disk_core::live::LiveIndex::run(watched, cancel, || {
            let _ = tx.send(());
        })
    });
    std::thread::sleep(Duration::from_millis(550));
    fs::rename(&sub, d.0.join("old")).unwrap();
    fs::create_dir(&sub).unwrap();
    let result = rx.recv_timeout(Duration::from_secs(12));
    token.stop();
    watcher.join().unwrap();
    result.unwrap();
    assert_eq!(tree.read().unwrap().size(0), run().size(0));
}
