use super::*;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
pub(super) const ALL: &str = "__all__";
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Walking,
    Recognizing,
    Saving,
}

#[derive(Default)]
pub(super) struct Slot {
    pub report: Option<Arc<Report>>,
    pub durable: Option<Arc<Report>>,
    pub tree: Arc<RwLock<ScanTree>>,
    pub cancel: CancelToken,
    pub dirty: Arc<AtomicBool>,
    pub writer: Arc<Mutex<()>>,
    pub live: bool,
    stage: Option<Stage>,
    pub progress: (u64, u64),
    pub privacy: bool,
}
impl Slot {
    /// Called with both the writer guard and app state lock held.
    fn install(
        &mut self,
        scan: &CancelToken,
        report: Arc<Report>,
        tree: Arc<RwLock<ScanTree>>,
    ) -> bool {
        if scan.stopped() || EXITING.load(SeqCst) {
            return false;
        }
        self.cancel.stop();
        self.cancel = Default::default();
        self.tree = tree;
        self.report = Some(report.clone());
        self.durable = Some(report);
        self.privacy = false;
        self.live = true;
        self.dirty = Arc::new(AtomicBool::new(true));
        true
    }
}
impl AppState {
    fn report_at(&self, scope: &str, revision: u64) -> Option<Arc<Report>> {
        if self.scope != scope || self.revision != revision {
            return None;
        }
        self.report.clone()
    }

    pub fn visible(&self) -> impl Iterator<Item = &Slot> {
        self.slots
            .iter()
            .filter(|(id, p)| p.report.is_some() && (self.scope == ALL || &self.scope == *id))
            .map(|(_, p)| p)
    }
    pub fn route(&self, path: &str) -> Option<&Slot> {
        self.visible()
            .find(|p| Path::new(path).starts_with(&p.report.as_ref().unwrap().root))
    }
    pub fn stop(&self) {
        self.cancel.stop();
        for p in self.slots.values() {
            p.cancel.stop()
        }
    }
    fn progress(&self) -> ScanPhase {
        let (files, bytes) = self
            .slots
            .values()
            .fold((0, 0), |(f, b), p| (f + p.progress.0, b + p.progress.1));
        // Parallel drives share one indicator. Show the earliest active operation.
        match self.slots.values().filter_map(|p| p.stage).min() {
            Some(Stage::Walking) => ScanPhase::Scanning { files, bytes },
            Some(Stage::Recognizing) => ScanPhase::Recognizing { files, bytes },
            Some(Stage::Saving) => ScanPhase::Saving { files, bytes },
            None => ScanPhase::Loading,
        }
    }
    fn notify_progress(&mut self, app: &AppHandle) {
        let phase = self.progress();
        if self.phase != phase {
            self.phase = phase;
            // Serialize notifications with state changes from other drives.
            let _ = app.emit("scan-progress", &self.phase);
        }
    }
    pub fn project(&mut self) {
        let ids: HashSet<_> = self
            .slots
            .values()
            .filter_map(|p| p.report.as_ref())
            .flat_map(|r| &r.things)
            .flat_map(|t| &t.items)
            .map(|i| &i.id)
            .collect();
        self.selected.retain(|id| ids.contains(id));
        let reports: Vec<_> = self.visible().filter_map(|p| p.report.clone()).collect();
        self.privacy_scanned = !reports.is_empty() && self.visible().all(|p| p.privacy);
        self.live = if !reports.is_empty() && self.visible().all(|p| p.live) {
            LiveState::Live
        } else {
            LiveState::Off
        };
        self.report = merge(&reports);
        self.changed();
        self.publish();
    }
}
fn merge(reports: &[Arc<Report>]) -> Option<Arc<Report>> {
    if reports.len() < 2 {
        return reports.first().cloned();
    }
    let mut r = Report {
        volume_id: ALL.into(),
        root: ALL.into(),
        volume: VolumeInfo {
            id: ALL.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut seen = HashMap::<String, usize>::new();
    for x in reports {
        r.volume.free += x.volume.free;
        r.volume.total += x.volume.total;
        r.volume.used += x.volume.used;
        r.created_at = r.created_at.max(x.created_at);
        r.user_files += x.user_files;
        r.scanned_files += x.scanned_files;
        r.scanned_bytes += x.scanned_bytes;
        r.logical_bytes += x.logical_bytes;
        r.denied_dirs += x.denied_dirs;
        for t in &x.things {
            let mut t = t.clone();
            if t.kind == ThingKind::System {
                t.id = format!("{}:{}", x.volume_id, t.id);
                t.title = format!("{} · {}", x.volume.mount_point, t.title);
            }
            if matches!(t.kind, ThingKind::App | ThingKind::LargeFile) {
                if let Some(&i) = seen.get(&t.id) {
                    let row = &mut r.things[i];
                    row.bytes += t.bytes;
                    row.reclaimable += t.reclaimable;
                    for item in t.items {
                        if !row.items.iter().any(|a| a.id == item.id) {
                            row.items.push(item)
                        }
                    }
                    continue;
                }
                seen.insert(t.id.clone(), r.things.len());
            }
            r.things.push(t);
        }
    }
    r.things.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    r.applications = r
        .things
        .iter()
        .filter(|x| x.kind == ThingKind::App)
        .map(|x| x.bytes)
        .sum();
    Some(Arc::new(r))
}
#[tauri::command]
pub(super) async fn get_volume_report(
    app: AppHandle,
    id: String,
    revision: u64,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Shared>();
        let m = state.lock().unwrap();
        let report = m.report_at(&id, revision);
        drop(m);
        json!(report.as_deref())
    })
    .await
    .map_err(err)
}
#[tauri::command]
pub(super) async fn set_scope(app: AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Shared>();
        let mut m = state.lock().unwrap();
        if m.busy() || m.demo || (id != ALL && !m.slots.contains_key(&id)) {
            return Err("Unavailable".into());
        }
        m.scope = id;
        m.project();
        drop(m);
        update(&app);
        Ok(())
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub(super) async fn cancel_scan(app: AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Shared>();
        let m = state.lock().unwrap();
        if m.phase != ScanPhase::Idle {
            m.cancel.stop()
        }
    })
    .await;
}
#[tauri::command]
pub(super) async fn start_scan(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || begin(app, ids, true, false))
        .await
        .map_err(err)?
}
pub(super) fn rescan_current_sync(app: AppHandle, s: S) -> Result<(), String> {
    let m = s.lock().unwrap();
    if m.demo {
        return Ok(());
    }
    let mut ids: Vec<_> = m
        .visible()
        .map(|p| p.report.as_ref().unwrap().volume_id.clone())
        .collect();
    if ids.is_empty() {
        ids = m.settings.selected_volumes.clone()
    }
    drop(m);
    if ids.is_empty() {
        return Err("请先选择分区 / Select drives first".into());
    }
    begin(app, ids, false, false)
}
#[tauri::command]
pub(super) async fn rescan_current(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || rescan_current_sync(app.clone(), app.state()))
        .await
        .map_err(err)?
}
fn batches(disks: Vec<(Option<u32>, VolumeInfo)>) -> Vec<Vec<VolumeInfo>> {
    let serial = disks.iter().any(|(n, _)| n.is_none());
    let mut groups = std::collections::BTreeMap::new();
    for (n, v) in disks {
        groups
            .entry(if serial { None } else { n })
            .or_insert_with(Vec::new)
            .push(v)
    }
    groups.into_values().collect()
}
pub(super) fn begin_startup(
    app: AppHandle,
    ids: Vec<String>,
    background: bool,
) -> Result<(), String> {
    start(app, ids, true, true, background)
}

fn startup_superseded(resume: bool, generation: u64) -> bool {
    resume && generation != 0
}

#[test]
fn completed_manual_scan_supersedes_timer() {
    assert!(!startup_superseded(true, 0));
    assert!(startup_superseded(true, 1));
    assert!(!startup_superseded(false, 1));
}

pub(super) fn begin(
    app: AppHandle,
    ids: Vec<String>,
    replace: bool,
    resume: bool,
) -> Result<(), String> {
    start(app, ids, replace, resume, false)
}

fn start(
    app: AppHandle,
    ids: Vec<String>,
    replace: bool,
    resume: bool,
    background: bool,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let targets: Vec<_> = volume::list()
        .into_iter()
        .filter(|v| ids.contains(&v.id) && seen.insert(v.id.clone()))
        .collect();
    if targets.is_empty() || (!resume && targets.len() != ids.len()) {
        return Err("分区不可用 / Drive unavailable".into());
    }
    let state = app.state::<Shared>().inner().clone();
    let mut m = state.lock().unwrap();
    if m.demo || m.busy() {
        return Err("Busy".into());
    }
    if startup_superseded(resume, m.generation) {
        return Ok(());
    }
    if replace {
        m.slots.retain(|id, p| {
            if !ids.contains(id) {
                p.cancel.stop();
                false
            } else {
                true
            }
        });
        m.scope = ALL.into();
    }
    for p in m.slots.values_mut() {
        p.stage = None;
        p.progress = (0, 0)
    }
    for v in &targets {
        m.slots.entry(v.id.clone()).or_default();
    }
    m.generation += 1;
    m.phase = ScanPhase::Loading;
    m.cancel = Default::default();
    m.register_tasks();
    let cancel = m.cancel.clone();
    m.project();
    drop(m);
    update(&app);
    thread::spawn(move || {
        background_priority(background);
        let groups = batches(
            targets
                .into_iter()
                .map(|v| (volume::physical_disk(&v.mount_point), v))
                .collect(),
        );
        let queue = Mutex::new(groups.into_iter());
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    background_priority(background);
                    loop {
                        let Some(group) = queue.lock().unwrap().next() else {
                            break;
                        };
                        for v in group {
                            if cancel.stopped() {
                                return;
                            }
                            let result = scan_one(&app, &state, &v, &cancel, resume);
                            {
                                let mut m = state.lock().unwrap();
                                if let Some(p) = m.slots.get_mut(&v.id) {
                                    p.stage = None;
                                }
                                if m.slots.values().any(|p| p.stage.is_some()) {
                                    m.notify_progress(&app);
                                }
                            }
                            if let Err(e) = result {
                                if !cancel.stopped() {
                                    let _ =
                                        app.emit("scan-error", format!("{} {e}", v.mount_point));
                                }
                            }
                        }
                    }
                });
            }
        });
        let mut m = state.lock().unwrap();
        m.slots.retain(|_, p| p.report.is_some());
        m.phase = ScanPhase::Idle;
        let _ = app.emit("scan-progress", &m.phase);
        m.project();
        drop(m);
        update(&app);
    });
    Ok(())
}

fn scan_one(
    app: &AppHandle,
    state: &Shared,
    v: &VolumeInfo,
    c: &CancelToken,
    resume: bool,
) -> Result<(), String> {
    let root = &v.mount_point;
    let engine = if resume {
        disk_core::scanner::resume
    } else {
        disk_core::scanner::scan_best
    };
    let progress = |stage, files, bytes| {
        let mut m = state.lock().unwrap();
        if let Some(p) = m.slots.get_mut(&v.id) {
            p.stage = Some(stage);
            p.progress = (files, bytes);
            m.notify_progress(app);
        }
    };
    let walk = |files, bytes| progress(Stage::Walking, files, bytes);
    walk(0, 0);
    let t = engine(root, &v.id, c, &walk).map_err(err)?;
    if c.stopped() {
        return Ok(());
    }
    let (files, bytes) = (t.nodes[0].files, t.nodes[0].bytes);
    let vol = volume::current(root).map_err(err)?;
    if vol.id != v.id {
        return Err("Volume changed".into());
    }
    progress(Stage::Recognizing, files, bytes);
    let r = Arc::new(report(&t, vol));
    if c.stopped() {
        return Ok(());
    }
    // The slot swap is the commit point. Keep watching the old tree until then.
    let writer = state
        .lock()
        .unwrap()
        .slots
        .get(&v.id)
        .ok_or("Disconnected")?
        .writer
        .clone();
    let guard = writer.lock().unwrap();
    let initial_revision = t.tree_revision;
    let tree = Arc::new(RwLock::new(t));
    let mut m = state.lock().unwrap();
    let p = m.slots.get_mut(&v.id).ok_or("Disconnected")?;
    if !Arc::ptr_eq(&writer, &p.writer) {
        return Err("Volume changed".into());
    }
    let previous = p.report.clone();
    if !p.install(c, r.clone(), tree.clone()) {
        return Ok(());
    }
    let token = p.cancel.clone();
    let dirty = p.dirty.clone();
    if let Some(old) = previous {
        for i in old.things.iter().flat_map(|t| &t.items) {
            m.selected.remove(&i.id);
        }
    }
    m.selected.extend(
        r.things
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| i.preselected)
            .map(|i| i.id.clone()),
    );
    m.register_tasks();
    m.project();
    drop(m);
    update(app);
    let (app, state, id, root) = (app.clone(), state.clone(), v.id.clone(), root.clone());
    let app_for_error = app.clone();
    let live_writer = writer.clone();
    let initial_tree = tree.clone();
    let initial_dirty = dirty.clone();
    let snapshot = initial_tree.read().unwrap();
    thread::spawn(move || {
        let activity = std::cell::RefCell::new(disk_core::activity::ActivityCache::default());
        LiveIndex::run_tracked(tree.clone(), token.clone(), dirty.clone(), |save| {
            let Ok(vol) = volume::current(&root) else {
                return;
            };
            if vol.id != id || token.stopped() {
                return;
            }
            let fresh = {
                let _lock = save.then(|| live_writer.lock().unwrap());
                if token.stopped() {
                    return;
                }
                let t = tree.read().unwrap();
                let r = disk_core::recognizers::report_with_activity(&t, vol, || {
                    activity.borrow_mut().load_for_tree(&t)
                });
                if save
                    && !token.stopped()
                    && ReportStore::open().and_then(|db| db.save(&r, &t)).is_ok()
                {
                    dirty.store(false, SeqCst)
                }
                Arc::new(r)
            };
            let mut m = state.lock().unwrap();
            let Some(p) = m.slots.get_mut(&id) else {
                return;
            };
            if token.stopped() || !Arc::ptr_eq(&p.tree, &tree) {
                return;
            }
            p.durable = Some(fresh.clone());
            let mut view = fresh;
            if p.privacy {
                for row in p
                    .report
                    .iter()
                    .flat_map(|r| &r.things)
                    .filter(|x| x.kind == ThingKind::Browser)
                {
                    let records = row.items.iter().filter(|i| i.tier == Tier::Erase);
                    let r = Arc::make_mut(&mut view);
                    if let Some(current) = r.things.iter_mut().find(|b| b.id == row.id) {
                        current.items.extend(records.cloned());
                    } else if records.clone().next().is_some() {
                        let mut x = row.clone();
                        x.items.retain(|i| i.tier == Tier::Erase);
                        x.bytes = 0;
                        x.reclaimable = 0;
                        r.things.push(x)
                    }
                }
            }
            p.report = Some(view);
            if m.scope != ALL && m.scope != id {
                return;
            }
            // Build the expensive merged report, index and hard-link plan outside the state lock.
            let revision = m.revision;
            let selected = m.selected.clone();
            let reports: Vec<_> = m.visible().filter_map(|p| p.report.clone()).collect();
            drop(m);
            let projected = merge(&reports);
            let index = Arc::new(KindIndex::new(projected.as_deref()));
            let plan = projected
                .as_ref()
                .map(|r| Planner::plan(&r.things, &selected))
                .unwrap_or_default();
            let mut m = state.lock().unwrap();
            if token.stopped() {
                return;
            }
            if m.revision == revision && m.selected == selected {
                m.report = projected;
                m.index = index;
                m.cached_plan = Arc::new(plan);
                m.revision += 1;
                m.publish();
            } else {
                m.project()
            }
            drop(m);
            let _ = app.emit("live-update", ());
        });
        if !token.stopped() {
            let mut m = state.lock().unwrap();
            if let Some(p) = m.slots.get_mut(&id) {
                if Arc::ptr_eq(&tree, &p.tree) {
                    p.live = false;
                    m.project();
                }
            }
            drop(m);
            update(&app);
        }
    });
    let t = snapshot;
    progress(Stage::Saving, files, bytes);
    match ReportStore::open().and_then(|db| db.save(&r, &t)) {
        Ok(()) if t.tree_revision == initial_revision => initial_dirty.store(false, SeqCst),
        Err(e) => {
            let _ = app_for_error.emit("scan-error", format!("Unsaved: {e}"));
        }
        _ => {}
    }
    drop(guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &str) -> Arc<Report> {
        let volume = VolumeInfo {
            id: root.into(),
            mount_point: root.into(),
            total: 100,
            free: 40,
            used: 60,
            ..Default::default()
        };
        let things = [ThingKind::App, ThingKind::LargeFile, ThingKind::System]
            .into_iter()
            .map(|kind| {
                let id = format!("{kind:?}");
                Thing {
                    items: vec![ReclaimItem {
                        id: format!("{root}{id}"),
                        ..Default::default()
                    }],
                    id,
                    kind,
                    bytes: 10,
                    ..Default::default()
                }
            })
            .collect();
        Arc::new(Report {
            volume,
            volume_id: root.into(),
            root: root.into(),
            things,
            scanned_files: 7,
            ..Default::default()
        })
    }
    #[test]
    fn cancelled_install_keeps_listener_and_report() {
        let old = fixture("old");
        let mut slot = Slot {
            live: true,
            report: Some(old.clone()),
            ..Default::default()
        };
        let listener = slot.cancel.clone();
        let cancel = CancelToken::default();
        cancel.stop();
        assert!(!slot.install(&cancel, fixture("new"), Default::default()));
        assert!(slot.live && !listener.stopped());
        assert!(Arc::ptr_eq(slot.report.as_ref().unwrap(), &old));
        assert!(slot.install(&Default::default(), fixture("new"), Default::default()));
        assert!(listener.stopped() && !slot.cancel.stopped() && slot.dirty.load(SeqCst));
    }
    #[test]
    fn ipc_rejects_stale_projection() {
        let m = AppState {
            scope: ALL.into(),
            revision: 9,
            report: Some(fixture("test")),
            ..Default::default()
        };
        assert!(m.report_at(ALL, 9).is_some());
        assert!(m.report_at(ALL, 8).is_none());
        assert!(m.report_at("test", 9).is_none());
    }
    #[test]
    fn grouping_and_unknown_fallback() {
        let d = |n| (n, VolumeInfo::default());
        let g = batches(vec![d(Some(1)), d(Some(2)), d(Some(1))]);
        assert_eq!(g.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(batches(vec![d(Some(1)), d(None), d(Some(2))]).len(), 1);
    }
    #[test]
    fn combined_categories_and_system_by_drive() {
        let r = merge(&[fixture("C:\\"), fixture("D:\\")]).unwrap();
        assert_eq!(r.root, ALL);
        assert_eq!(
            (
                r.volume.total,
                r.volume.used,
                r.volume.free,
                r.scanned_files
            ),
            (200, 120, 80, 14)
        );
        assert_eq!(r.things.len(), 4);
        assert_eq!(r.applications, 20);
        assert_eq!(
            r.things.iter().map(|x| &x.id).collect::<HashSet<_>>().len(),
            4
        );
        assert_eq!(r.things.iter().filter(|x| x.items.len() == 2).count(), 2);
    }
    #[test]
    fn independent_volumes_keep_selection() {
        let mut m = AppState::default();
        for root in ["C:\\", "D:\\"] {
            m.slots.insert(
                root.into(),
                Slot {
                    report: Some(fixture(root)),
                    ..Default::default()
                },
            );
            m.selected.insert(format!("{root}App"));
        }
        for scope in ["C:\\", "D:\\", ALL] {
            m.scope = scope.into();
            m.project();
            assert_eq!(m.selected.len(), 2);
            assert_eq!(m.report.as_ref().unwrap().root, scope);
        }
        m.slots.remove("D:\\");
        m.project();
        assert_eq!(m.selected, HashSet::from(["C:\\App".into()]));
    }
    #[test]
    fn parallel_scan_reports_earliest_active_stage_and_keeps_totals() {
        let mut m = AppState::default();
        for id in ["a", "b"] {
            m.slots.insert(
                id.into(),
                Slot {
                    stage: Some(Stage::Walking),
                    progress: (3, 20),
                    ..Default::default()
                },
            );
        }
        m.slots.get_mut("a").unwrap().stage = Some(Stage::Recognizing);
        assert_eq!(
            json!(m.progress()),
            json!({"scanning":{"files":6,"bytes":40}})
        );
        m.slots.get_mut("b").unwrap().stage = Some(Stage::Recognizing);
        m.slots.get_mut("a").unwrap().stage = Some(Stage::Saving);
        assert_eq!(
            json!(m.progress()),
            json!({"recognizing":{"files":6,"bytes":40}})
        );
        m.slots.get_mut("b").unwrap().stage = None;
        assert_eq!(
            json!(m.progress()),
            json!({"saving":{"files":6,"bytes":40}})
        );
        m.slots.get_mut("a").unwrap().stage = None;
        assert_eq!(m.progress(), ScanPhase::Loading);
    }

    #[test]
    fn scoped_routes_and_busy_exit() {
        let mut m = AppState {
            scope: ALL.into(),
            phase: ScanPhase::Loading,
            run: Some(Default::default()),
            ..Default::default()
        };
        for root in ["C:\\", "D:\\"] {
            m.slots.insert(
                root.into(),
                Slot {
                    report: Some(fixture(root)),
                    stage: Some(Stage::Walking),
                    progress: (3, 20),
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            m.progress(),
            ScanPhase::Scanning {
                files: 6,
                bytes: 40
            }
        );
        assert!(m.route("D:\\test").is_some());
        m.scope = "C:\\".into();
        assert!(m.route("D:\\test").is_none());
        assert!(m.route("C:\\test").is_some());
        m.stop();
        assert!(m.cancel.stopped() && m.slots.values().all(|p| p.cancel.stopped()));
    }
}
