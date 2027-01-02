use crate::{tree::*, volume::wide};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::*},
        Arc, Mutex,
    },
    time::Instant,
};
use windows::{
    core::PCWSTR,
    Win32::{Storage::FileSystem::GetCompressedFileSizeW, System::Threading::*},
};
#[derive(Clone, Default)]
pub struct CancelToken(Arc<CancelState>);
#[derive(Default)]
struct CancelState {
    event: std::sync::OnceLock<std::os::windows::io::OwnedHandle>,
    stopped: AtomicBool,
    signal: std::sync::OnceLock<(
        Mutex<Option<crossbeam_channel::Sender<()>>>,
        crossbeam_channel::Receiver<()>,
    )>,
}
impl CancelToken {
    pub fn stop(&self) {
        self.0.stopped.store(true, Release);
        if let Some(ev) = self.0.event.get() {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                windows_sys::Win32::System::Threading::SetEvent(ev.as_raw_handle());
            }
        }
        if let Some((tx, _)) = self.0.signal.get() {
            tx.lock().unwrap().take();
        }
    }
    pub(crate) fn wait_handle(&self) -> std::io::Result<&std::os::windows::io::OwnedHandle> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
        if self.0.event.get().is_none() {
            let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if raw.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let _ = self
                .0
                .event
                .set(unsafe { OwnedHandle::from_raw_handle(raw) });
        }
        let event = self.0.event.get().unwrap();
        if self.stopped() {
            unsafe {
                SetEvent(event.as_raw_handle());
            }
        }
        Ok(event)
    }
    pub fn stopped(&self) -> bool {
        self.0.stopped.load(Acquire)
    }
    // Dropping the only sender wakes every pending pipe operation on this token.
    pub(crate) fn cancelled(&self) -> &crossbeam_channel::Receiver<()> {
        let (tx, rx) = self.0.signal.get_or_init(|| {
            let (tx, rx) = crossbeam_channel::bounded(0);
            (Mutex::new(Some(tx)), rx)
        });
        if self.stopped() {
            tx.lock().unwrap().take();
        }
        rx
    }
}
pub const CLOUD: u32 = 0x00441000;
pub fn long(p: &str) -> PathBuf {
    if p.starts_with(r"\\?\") {
        return p.into();
    }
    if let Some(unc) = p.strip_prefix(r"\\") {
        return PathBuf::from(format!(r"\\?\UNC\{}", unc));
    }
    PathBuf::from(format!(r"\\?\{}", p))
}
pub fn local(p: &Path) -> bool {
    p.ancestors()
        .filter(|a| !a.as_os_str().is_empty())
        .all(|a| fs::symlink_metadata(a).is_ok_and(|m| m.file_attributes() & (CLOUD | 1024) == 0))
}
struct Job<'a> {
    batch: bool,
    hint: Option<fs::File>,
    tree: Mutex<ScanTree>,
    cancel: &'a CancelToken,
    notify: &'a (dyn Fn(u64, u64) + Sync),
    count: AtomicU64,
    total: AtomicU64,
    tick: Mutex<Instant>,
    keep: std::collections::HashMap<&'a str, Option<u64>>,
}
impl Job<'_> {
    fn visit<'s>(
        &'s self,
        scope: &rayon::Scope<'s>,
        path: PathBuf,
        id: usize,
        fold: bool,
        frn: u64,
    ) {
        if self.cancel.stopped() {
            return;
        }
        let mut part = SmNode::default();

        let mut kids = vec![];
        let packed = if !self.batch && !fold {
            super::mft::by_path(&path, self.cancel, id == 0 && !self.keep.is_empty()).ok()
        } else {
            self.hint
                .as_ref()
                .and_then(|h| super::mft::entries(h, frn, self.cancel).ok())
        };
        let entries: Box<dyn Iterator<Item = std::io::Result<super::mft::Entry>>> =
            if let Some(list) = packed {
                part.directory_id = list.directory_id;
                Box::new(list)
            } else {
                if self.cancel.stopped() {
                    return;
                }
                if self.batch && !local(&path) {
                    let mut t = self.tree.lock().unwrap();
                    t.nodes[id].flags |= SM_F_DENIED;
                    t.denied += 1;
                    return;
                }
                match fs::read_dir(&path) {
                    Err(_) => {
                        part.flags |= SM_F_DENIED;
                        Box::new(std::iter::empty())
                    }
                    Ok(entries) => Box::new(entries.map(|e| {
                        let e = e?;
                        let m = e.metadata()?;
                        Ok(super::mft::Entry {
                            name: e
                                .file_name()
                                .into_string()
                                .map_err(|_| std::io::ErrorKind::InvalidData)?,
                            directory_id: None,
                            attr: m.file_attributes(),
                            modified: m.last_write_time(),
                            len: m.len(),
                        })
                    })),
                }
            };
        for entry in entries {
            if self.cancel.stopped() {
                return;
            }
            let Ok(super::mft::Entry {
                name,
                directory_id,
                attr,
                modified,
                len,
            }) = entry
            else {
                part.flags |= SM_F_DENIED;
                continue;
            };
            let cloud = attr & CLOUD != 0;
            if attr & 1024 != 0 && !cloud {
                continue;
            }
            let dir = attr & 16 != 0;
            let marker = mark(&name);
            if !fold && !cloud {
                part.marks |= marker
            }
            let mut node = SmNode {
                dir,
                directory_id: if dir { directory_id } else { None },
                name,
                modified: (modified / 10000000) as i64 - 11644473600,
                ..Default::default()
            };
            if cloud {
                node.flags |= SM_F_DATALESS
            }
            if !dir {
                node.logical = len;
                node.files = 1;
                node.bytes = if cloud {
                    0
                } else if attr & 0xa00 != 0 {
                    let mut hi = 0;
                    let w = wide(&path.join(&node.name).to_string_lossy());
                    let lo = unsafe { GetCompressedFileSizeW(PCWSTR(w.as_ptr()), Some(&mut hi)) };
                    if lo == u32::MAX {
                        len
                    } else {
                        (hi as u64) << 32 | lo as u64
                    }
                } else {
                    len
                };
                part.files += 1;
                part.logical += node.logical;
                part.bytes += node.bytes;
                if !fold
                    && (cloud
                        || node.logical >= 1048576
                        || marker != 0 && !matches!(marker, SM_M_VIDEO_FILES | SM_M_IMAGE_SEQUENCE))
                {
                    kids.push((node, None))
                }
            } else if self.batch && !cloud {
                if !fold {
                    kids.push((node, None))
                }
            } else if fold {
                if !cloud {
                    let p = path.join(&node.name);
                    scope.spawn(move |sc| self.visit(sc, p, id, true, 0))
                }
            } else {
                if collapsed(&node.name) {
                    if !cloud && node.directory_id.is_none() {
                        node.directory_id = super::shared::directory_id(&path.join(&node.name))
                    }
                    node.flags |= SM_F_COLLAPSED
                }
                let read = !(cloud
                    || id == 0
                        && self
                            .keep
                            .get(node.name.as_str())
                            .is_some_and(|id| id.is_none() || *id == node.directory_id));
                let p = read.then(|| path.join(&node.name));
                kids.push((node, p))
            }
        }
        let count = self.count.fetch_add(part.files, Relaxed) + part.files;
        let bytes = self.total.fetch_add(part.bytes, Relaxed) + part.bytes;
        if let Ok(mut t) = self.tick.try_lock() {
            if t.elapsed().as_millis() > 125 {
                (self.notify)(count, bytes);
                *t = Instant::now()
            }
        }
        let mut tree = self.tree.lock().unwrap();
        tree.denied += (part.flags != 0) as u64;
        let n = &mut tree.nodes[id];
        if !fold && part.directory_id.is_some() {
            n.directory_id = part.directory_id;
        }
        n.flags |= part.flags;
        n.marks |= part.marks;
        n.bytes += part.bytes;
        n.logical += part.logical;
        n.files += part.files;
        let existing: std::collections::HashMap<_, _> = if self.batch && !fold {
            tree.children(id)
                .iter()
                .map(|&j| (tree.nodes[j].name.clone(), j))
                .collect()
        } else {
            Default::default()
        };
        for (k, p) in kids {
            if self.batch && k.dir && k.flags == 0 {
                if let Some(&j) = existing.get(&k.name) {
                    tree.nodes[j].modified = k.modified;
                }
                continue;
            }
            let collapse = k.flags & 1 != 0;
            let i = tree.add(k, Some(id));
            if let Some(p) = p {
                scope.spawn(move |sc| self.visit(sc, p, i, collapse, 0))
            }
        }
    }
}
pub fn scan(
    path: &str,
    vol: &str,
    cancel: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
    keep: &[String],
) -> anyhow::Result<ScanTree> {
    scan_inner(
        path,
        vol,
        cancel,
        notify,
        keep.iter().map(|s| (s.as_str(), None)).collect(),
    )
}
// Compare the ID from the directory entry we actually enumerate. An earlier
// path probe can race a rename and costs one extra open per child.
pub(crate) fn scan_patch(
    path: &str,
    vol: &str,
    cancel: &CancelToken,
    keep: &std::collections::HashMap<String, u64>,
) -> anyhow::Result<ScanTree> {
    scan_inner(
        path,
        vol,
        cancel,
        &|_, _| {},
        keep.iter()
            .map(|(name, id)| (name.as_str(), Some(*id)))
            .collect(),
    )
}
fn scan_inner(
    path: &str,
    vol: &str,
    cancel: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
    keep: std::collections::HashMap<&str, Option<u64>>,
) -> anyhow::Result<ScanTree> {
    let p = long(path);
    anyhow::ensure!(local(&p) && p.is_dir(), "Unsafe or unavailable scan root");
    let fold = p
        .file_name()
        .is_some_and(|n| collapsed(&n.to_string_lossy()));
    let mut tree = ScanTree {
        volume_id: vol.into(),
        ..Default::default()
    };
    tree.add(
        SmNode {
            name: path.into(),
            dir: true,
            flags: fold as u32,
            ..Default::default()
        },
        None,
    );
    let job = Job {
        batch: false,
        hint: None,
        tree: Mutex::new(tree),
        cancel,
        notify,
        count: 0.into(),
        total: 0.into(),
        tick: Mutex::new(Instant::now()),
        keep,
    };
    scan_pool()?.scope(|sc| job.visit(sc, p, 0, fold, 0));
    anyhow::ensure!(!cancel.stopped(), "Cancelled");
    finish(job)
}
// Keep one pool through a burst, then release its worker stacks and TLS buffers.
thread_local! {
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Only called on dedicated threads. Windows restores scheduling on thread exit.
pub fn background_priority(background: bool) {
    use windows::Win32::System::Threading::*;
    if background {
        BACKGROUND.set(true);
        unsafe {
            if SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_err() {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
        }
    }
}

fn scan_pool() -> std::io::Result<Arc<rayon::ThreadPool>> {
    use std::time::Duration;
    type Lease = (Arc<rayon::ThreadPool>, Instant);
    static POOL: Mutex<Option<Lease>> = Mutex::new(None);
    const GRACE: Duration = Duration::from_secs(3);
    let mut slot = POOL.lock().unwrap();
    if let Some((pool, last)) = slot.as_mut() {
        *last = Instant::now();
        return Ok(pool.clone());
    }
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(6)
            .start_handler(|_| unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            })
            .build()
            .map_err(std::io::Error::other)?,
    );
    std::thread::Builder::new()
        .name("scan-idle".into())
        .spawn(|| loop {
            std::thread::sleep(GRACE);
            let mut slot = POOL.lock().unwrap();
            if slot
                .as_ref()
                .is_some_and(|(pool, last)| Arc::strong_count(pool) == 1 && last.elapsed() >= GRACE)
            {
                let expired = slot.take();
                drop(slot);
                drop(expired);
                return;
            }
        })?;
    *slot = Some((pool.clone(), Instant::now()));
    Ok(pool)
}
pub(super) fn batches(
    tree: ScanTree,
    jobs: Vec<(PathBuf, usize, bool, u64)>,
    cancel: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
) -> anyhow::Result<ScanTree> {
    let job = Job {
        batch: true,
        hint: super::mft::root_hint(&tree.nodes[0].name),
        tree: Mutex::new(tree),
        cancel,
        notify,
        count: 0.into(),
        total: 0.into(),
        tick: Mutex::new(Instant::now()),
        keep: Default::default(),
    };
    let j = &job;
    let background = BACKGROUND.get();
    rayon::ThreadPoolBuilder::new()
        .start_handler(move |_| background_priority(background))
        .num_threads(8)
        .build()?
        .scope(|scope| {
            for chunk in jobs.chunks(64) {
                if cancel.stopped() {
                    break;
                }
                scope.spawn(move |sc| {
                    for (p, i, f, frn) in chunk {
                        j.visit(sc, p.clone(), *i, *f, *frn)
                    }
                })
            }
        });
    finish(job)
}
fn finish(job: Job) -> anyhow::Result<ScanTree> {
    anyhow::ensure!(!job.cancel.stopped(), "Cancelled");
    let mut tree = job.tree.into_inner().unwrap();
    for i in (1..tree.nodes.len()).rev() {
        if i % 1024 == 0 {
            anyhow::ensure!(!job.cancel.stopped(), "Cancelled");
        }
        if !tree.nodes[i].dir {
            continue;
        }
        let (p, c) = tree.nodes.split_at_mut(i);
        let n = &c[0];
        let a = &mut p[n.parent.unwrap()];
        a.bytes += n.bytes;
        a.files += n.files;
        a.logical += n.logical
    }
    Ok(tree)
}

#[test]
fn burst_pool_expires_and_restarts() {
    let first = scan_pool().unwrap();
    let old = Arc::downgrade(&first);
    assert!(Arc::ptr_eq(&first, &scan_pool().unwrap()));
    drop(first);
    let deadline = Instant::now() + std::time::Duration::from_secs(12);
    while old.strong_count() > 0 && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(old.strong_count(), 0);
    assert_eq!(scan_pool().unwrap().install(|| 42), 42);
}

#[test]
fn stop_event_is_sticky_before_and_after_registration() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    };
    for early in [true, false] {
        let token = CancelToken::default();
        if early {
            token.stop()
        }
        let event = token.wait_handle().unwrap().as_raw_handle();
        if !early {
            assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_TIMEOUT);
            token.clone().stop()
        }
        assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_OBJECT_0);
        assert_eq!(unsafe { WaitForSingleObject(event, 0) }, WAIT_OBJECT_0);
    }
}
