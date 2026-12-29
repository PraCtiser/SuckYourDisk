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
pub struct CancelToken(Arc<AtomicBool>);
impl CancelToken {
    pub fn stop(&self) {
        self.0.store(true, Release)
    }
    pub fn stopped(&self) -> bool {
        self.0.load(Acquire)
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
    keep: &'a [String],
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
        let packed = self
            .hint
            .as_ref()
            .and_then(|h| super::mft::entries(h, frn).ok());
        let entries: Box<dyn Iterator<Item = std::io::Result<super::mft::Entry>>> =
            if let Some(list) = packed {
                Box::new(list.into_iter().map(Ok))
            } else {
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
                    node.flags |= SM_F_COLLAPSED
                }
                let read = !cloud && !(id == 0 && self.keep.contains(&node.name));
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
    rayon::ThreadPoolBuilder::new()
        .num_threads(6)
        .start_handler(|_| unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        })
        .build()?
        .scope(|sc| job.visit(sc, p, 0, fold, 0));
    anyhow::ensure!(!cancel.stopped(), "Cancelled");
    finish(job)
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
        keep: &[],
    };
    let j = &job;
    rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()?
        .scope(|scope| {
            for chunk in jobs.chunks(64) {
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
