pub mod rdcw;
pub mod usn;
use crate::{scanner::walker::*, tree::*};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
pub struct LiveIndex;
fn discard(tree: &mut ScanTree, id: usize) {
    tree.accounting.get_mut().unwrap().remove(&id);
    let old = std::mem::take(&mut tree.nodes[id]);
    tree.denied = tree
        .denied
        .saturating_sub((old.flags & SM_F_DENIED != 0) as u64);
    for j in old.children {
        discard(tree, j)
    }
    tree.vacant.push(id)
}
fn graft(tree: &mut ScanTree, from: &mut ScanTree, i: usize, parent: usize) {
    let mut n = std::mem::take(&mut from.nodes[i]);
    let kids = std::mem::take(&mut n.children);
    tree.denied += (n.flags & SM_F_DENIED != 0) as u64;
    let id = tree.add(n, Some(parent));
    for j in kids {
        graft(tree, from, j, id)
    }
}
fn patch(t: &mut ScanTree, id: usize, mut fresh: ScanTree, keep: &[String]) {
    let mut ancestor = Some(id);
    while let Some(i) = ancestor {
        t.accounting.get_mut().unwrap().remove(&i);
        ancestor = t.parent(i)
    }
    let mut root = std::mem::take(&mut fresh.nodes[0]);
    let kids = std::mem::take(&mut root.children);
    let mut old = std::mem::take(&mut t.nodes[id]);
    t.denied = t
        .denied
        .saturating_sub((old.flags & SM_F_DENIED != 0) as u64)
        + (root.flags & SM_F_DENIED != 0) as u64;
    let keep: HashSet<_> = keep.iter().collect();
    let available: HashSet<_> = kids
        .iter()
        .map(|j| &fresh.nodes[*j])
        .filter(|n| n.dir && n.flags & SM_F_DATALESS == 0)
        .map(|n| &n.name)
        .collect();
    let mut retained = HashMap::new();
    for j in old.children.drain(..) {
        let n = &t.nodes[j];
        if n.dir && keep.contains(&n.name) && available.contains(&n.name) {
            retained.insert(n.name.clone(), j);
        } else {
            discard(t, j)
        }
    }
    root.name = old.name;
    root.parent = old.parent;
    root.modified = old.modified;
    for &j in retained.values() {
        let n = &t.nodes[j];
        root.bytes += n.bytes;
        root.logical += n.logical;
        root.files += n.files;
        root.children.push(j)
    }
    let new = (root.bytes, root.logical, root.files);
    t.nodes[id] = root;
    if let Some(p) = old.parent {
        t.update_node_and_ancestors(p, (old.bytes, old.logical, old.files), new)
    } else {
        t.tree_revision += 1
    }
    for j in kids {
        if !retained.contains_key(&fresh.nodes[j].name) {
            graft(t, &mut fresh, j, id)
        }
    }
}
fn retained(t: &ScanTree, i: usize, full: bool) -> Vec<String> {
    t.children(i)
        .iter()
        .map(|j| &t.nodes[*j])
        .filter(|n| !full && n.dir && n.flags & SM_F_DATALESS == 0)
        .map(|n| n.name.clone())
        .collect::<Vec<_>>()
}

fn schedule(t: &ScanTree, queue: &mut HashMap<String, (Instant, bool)>, path: &Path, full: bool) {
    if path.starts_with(crate::store::base()) {
        return;
    }
    let Some(i) = t.nearest(&path.to_string_lossy()) else {
        return;
    };
    let key = t.path(i);
    let n = &t.nodes[i];
    let delay = if n.files > 20000 {
        120
    } else if n.flags & 1 != 0 {
        60
    } else if n.files > 5000 {
        20
    } else {
        5
    };
    queue
        .entry(key)
        .or_insert((Instant::now() + Duration::from_secs(delay), false))
        .1 |= full;
}

struct Schedule {
    report: Instant,
    save: Instant,
    dirty: bool,
    unsaved: bool,
}
impl Schedule {
    fn due(&mut self, now: Instant) -> Option<bool> {
        let save = self.unsaved && now.duration_since(self.save).as_secs() >= 60;
        if !save && !self.dirty {
            return None;
        }
        if now.duration_since(self.report).as_secs() < 30 {
            return None;
        }
        self.report = now;
        self.dirty = false;
        if save {
            self.save = now;
            self.unsaved = false
        }
        Some(save)
    }
}
impl LiveIndex {
    pub fn run(tree: Arc<RwLock<ScanTree>>, cancel: CancelToken, notify: impl Fn()) {
        Self::watch(tree, cancel, false, None, |_| notify())
    }
    pub fn run_throttled(tree: Arc<RwLock<ScanTree>>, cancel: CancelToken, notify: impl Fn(bool)) {
        Self::watch(tree, cancel, true, None, notify)
    }
    pub fn run_tracked(
        tree: Arc<RwLock<ScanTree>>,
        cancel: CancelToken,
        dirty: Arc<std::sync::atomic::AtomicBool>,
        notify: impl Fn(bool),
    ) {
        Self::watch(tree, cancel, true, Some(dirty), notify)
    }
    fn watch(
        tree: Arc<RwLock<ScanTree>>,
        cancel: CancelToken,
        throttle: bool,
        dirty: Option<Arc<std::sync::atomic::AtomicBool>>,
        notify: impl Fn(bool),
    ) {
        let now = Instant::now();
        let mut timing = Schedule {
            report: now,
            save: now,
            dirty: false,
            unsaved: false,
        };
        let (root, vol, mut cursor) = {
            let t = tree.read().unwrap();
            (t.path(0), t.volume_id.clone(), t.journal)
        };
        let mut failures = 0;
        'watch: while !cancel.stopped() {
            let (tx, rx) = crossbeam_channel::bounded(8192);
            if cursor.is_none() {
                let r = root.clone();
                let c = cancel.clone();
                std::thread::spawn(move || {
                    if let Err(e) = rdcw::watch(&r, &c, tx) {
                        tracing::warn!("{e}")
                    }
                });
            }
            let mut queue = HashMap::new();
            let mut poll = Instant::now();
            while !cancel.stopped() {
                if throttle {
                    if let Some(save) = timing.due(Instant::now()) {
                        notify(save)
                    }
                }
                if let Some(start) = cursor {
                    if Instant::now() >= poll {
                        match usn::changes(&root, start, true) {
                            Ok(delta) => {
                                let t = tree.read().unwrap();
                                for p in delta.dirs {
                                    schedule(&t, &mut queue, &Path::new(&root).join(p), false)
                                }
                                cursor = Some(delta.cursor);
                                failures = 0
                            }
                            Err(_) => {
                                if !crate::volume::current(&root).is_ok_and(|v| v.id == vol) {
                                    return;
                                }
                                failures += 1;
                                let result = if failures > 1 {
                                    scan(&root, &vol, &cancel, &|_, _| {}, &[])
                                } else {
                                    crate::scanner::scan_best(&root, &vol, &cancel, &|_, _| {})
                                };
                                let Ok(mut fresh) = result else { return };
                                cursor = fresh.journal;
                                {
                                    let mut t = tree.write().unwrap();
                                    fresh.tree_revision = t.tree_revision + 1;
                                    *t = fresh
                                }
                                if throttle {
                                    timing.dirty = true;
                                    if let Some(d) = &dirty {
                                        d.store(true, std::sync::atomic::Ordering::SeqCst)
                                    }
                                    timing.unsaved = true
                                } else {
                                    notify(true)
                                }
                                continue 'watch;
                            }
                        }
                        poll = Instant::now() + Duration::from_secs(2)
                    }
                    std::thread::sleep(Duration::from_millis(250))
                } else {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(s) => {
                            let full = s.is_none();
                            let p = Path::new(&root).join(s.unwrap_or_default());
                            schedule(
                                &tree.read().unwrap(),
                                &mut queue,
                                p.parent().unwrap_or(&p),
                                full,
                            )
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                        _ => (),
                    }
                }
                let keys: Vec<_> = queue
                    .iter()
                    .filter(|(_, v)| v.0 <= Instant::now())
                    .map(|(k, _)| k.clone())
                    .collect();
                let mut changed = false;
                for key in keys {
                    let full = queue.remove(&key).unwrap().1;
                    let keep = {
                        let t = tree.read().unwrap();
                        let Some(i) = t.find(&key) else { continue };
                        retained(&t, i, full)
                    };
                    if let Ok(f) = scan(&key, &vol, &cancel, &|_, _| {}, &keep) {
                        let mut t = tree.write().unwrap();
                        if let Some(i) = t.find(&key) {
                            patch(&mut t, i, f, &keep);
                            changed = true
                        }
                    } else if !cancel.stopped() {
                        let p = Path::new(&key);
                        schedule(
                            &tree.read().unwrap(),
                            &mut queue,
                            p.parent().unwrap_or(p),
                            false,
                        )
                    }
                }
                // The durable cursor must never pass an outstanding patch.
                if queue.is_empty() && tree.read().unwrap().journal != cursor {
                    tree.write().unwrap().journal = cursor
                }
                if changed {
                    if throttle {
                        timing.dirty = true;
                        if let Some(d) = &dirty {
                            d.store(true, std::sync::atomic::Ordering::SeqCst)
                        }
                        timing.unsaved = true
                    } else {
                        notify(true)
                    }
                }
            }
        }
    }
}

#[test]
fn trailing_report_and_save() {
    let start = Instant::now();
    let mut s = Schedule {
        report: start,
        save: start,
        dirty: true,
        unsaved: true,
    };
    for (seconds, expected) in [
        (29, None),
        (30, Some(false)),
        (59, None),
        (60, Some(true)),
        (90, None),
    ] {
        assert_eq!(s.due(start + Duration::from_secs(seconds)), expected);
    }
}
