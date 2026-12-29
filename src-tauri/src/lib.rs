mod desktop;
mod shell;
use disk_core::{
    live::LiveIndex,
    models::*,
    reclaim::executor::execute,
    recognizers::{browsers, replace_browsers, report, Planner},
    scanner::walker::*,
    store::*,
    tree::*,
    volume,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    thread,
};
use tauri::{AppHandle, Emitter, Manager, State};
#[derive(Default)]
struct Model {
    parked: std::collections::HashMap<String, Model>,
    demo: bool,
    privacy_scanned: bool,
    report: Option<Arc<Report>>,
    tree: Arc<RwLock<ScanTree>>,
    cached_plan: CleanPlan,
    index: Arc<KindIndex>,
    selected: HashSet<String>,
    settings: Settings,
    phase: ScanPhase,
    live: LiveState,
    cancel: CancelToken,
    run: Option<CleanRunSnapshot>,
    generation: u64,
}
impl Model {
    fn switch(&mut self, id: &str) -> bool {
        if self.report.as_ref().is_some_and(|r| r.volume_id == id) {
            return true;
        }
        let mut parked = std::mem::take(&mut self.parked);
        let mut next = parked.remove(id).unwrap_or_default();
        next.settings = self.settings.clone();
        std::mem::swap(self, &mut next);
        if let Some(r) = &next.report {
            parked.insert(r.volume_id.clone(), next);
        }
        self.parked = parked;
        self.publish();
        self.report.is_some()
    }
    fn set(&mut self, r: Report) {
        self.privacy_scanned = false;
        self.selected = r
            .things
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| i.preselected)
            .map(|i| i.id.clone())
            .collect();
        self.report = Some(Arc::new(r));
        self.changed()
    }
    fn demo(&mut self) {
        for (_, p) in self.parked.drain() {
            p.cancel.stop()
        }
        self.cancel.stop();
        self.generation += 1;
        self.demo = true;
        self.live = LiveState::Off;
        self.phase = ScanPhase::Idle;
        let r = DemoData::report();
        let mut t = ScanTree::default();
        t.add(
            SmNode {
                name: r.root.clone(),
                bytes: r.volume.used,
                dir: true,
                ..Default::default()
            },
            None,
        );
        for x in &r.things {
            let id = t.add(
                SmNode {
                    name: x.title.clone(),
                    bytes: x.bytes,
                    dir: true,
                    ..Default::default()
                },
                Some(0),
            );
            t.add(
                SmNode {
                    name: x.items[0].label.clone(),
                    bytes: x.bytes,
                    ..Default::default()
                },
                Some(id),
            );
        }
        self.tree = Arc::new(RwLock::new(t));
        self.set(r);
        self.publish()
    }
    fn changed(&mut self) {
        self.index = Arc::new(KindIndex::new(self.report.as_deref()));
        self.cached_plan = self.plan();
    }
    fn selection(&mut self, changed: bool) -> Value {
        if changed {
            self.cached_plan = self.plan();
        }
        json!({"selected":self.selected,"plan":self.cached_plan})
    }
    fn plan(&self) -> CleanPlan {
        self.report
            .as_ref()
            .map(|r| Planner::plan(&r.things, &self.selected))
            .unwrap_or_default()
    }
    fn busy(&self) -> bool {
        self.run.is_some() || self.phase != ScanPhase::Idle
    }
}
type Shared = Arc<Mutex<Model>>;
type S<'a> = State<'a, Shared>;
#[tauri::command]
async fn get_state(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || get_state_sync(app.state()))
        .await
        .map_err(err)
}
fn get_state_sync(s: S) -> Value {
    let m = s.lock().unwrap();
    let report = m.report.clone();
    let tree = m.tree.clone();
    let mut snapshot = json!({
        "privacyScanned":m.privacy_scanned,
        "selected":m.selected,
        "plan":m.cached_plan,
        "demo":m.demo,
        "live":m.live,
        "phase":m.phase,
        "run":m.run
    });
    drop(m);
    snapshot["revision"] = json!(tree.read().unwrap().tree_revision);
    snapshot["report"] = json!(report.as_deref());
    snapshot
}
#[tauri::command]
async fn get_settings(app: AppHandle) -> Result<Settings, String> {
    tauri::async_runtime::spawn_blocking(move || get_settings_sync(app.state()))
        .await
        .map_err(err)
}
fn get_settings_sync(s: S) -> Settings {
    s.lock().unwrap().settings.clone()
}
#[tauri::command]
async fn update_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || update_settings_sync(app.state(), settings))
        .await
        .map_err(err)?
}
fn update_settings_sync(s: S, settings: Settings) -> Result<(), String> {
    let mut m = s.lock().unwrap();
    if !m.demo {
        std::fs::create_dir_all(base()).map_err(err)?;
        std::fs::write(base().join("settings.json"), json!(settings).to_string()).map_err(err)?
    }
    CLOSE_TO_TRAY.store(
        settings.close_to_tray_destroy_webview,
        std::sync::atomic::Ordering::Relaxed,
    );
    m.settings = settings;
    Ok(())
}
fn err(e: impl ToString) -> String {
    e.to_string()
}
#[tauri::command]
async fn list_volumes(app: AppHandle) -> Result<Vec<VolumeInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || list_volumes_sync(app.state()))
        .await
        .map_err(err)
}
fn list_volumes_sync(s: S) -> Vec<VolumeInfo> {
    if s.lock().unwrap().demo {
        vec![DemoData::report().volume]
    } else {
        volume::list()
    }
}
#[tauri::command]
async fn load_demo_mode(app: AppHandle, enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || load_demo_mode_sync(app.state(), enabled))
        .await
        .map_err(err)?
}
fn load_demo_mode_sync(s: S, enabled: bool) -> Result<(), String> {
    let mut m = s.lock().unwrap();
    if m.busy() {
        return Err("Busy".into());
    }
    if enabled {
        m.demo()
    } else {
        let settings = m.settings.clone();
        let generation = m.generation + 1;
        *m = Model {
            generation,
            settings,
            ..Default::default()
        }
    }
    m.publish();
    Ok(())
}
#[tauri::command]
async fn get_history(app: AppHandle, days: u32) -> Result<Vec<DayPoint>, String> {
    tauri::async_runtime::spawn_blocking(move || get_history_sync(app.state(), days))
        .await
        .map_err(err)?
}
fn get_history_sync(s: S, days: u32) -> Result<Vec<DayPoint>, String> {
    let m = s.lock().unwrap();
    if m.demo {
        return Ok(vec![]);
    }
    let id = m.report.as_ref().ok_or("No report")?.volume_id.clone();
    drop(m);
    ReportStore::open()
        .and_then(|db| db.history(&id, days))
        .map_err(err)
}
#[tauri::command]
async fn get_day_detail(app: AppHandle, day: String) -> Result<DayDetail, String> {
    tauri::async_runtime::spawn_blocking(move || get_day_detail_sync(app.state(), day))
        .await
        .map_err(err)?
}
fn get_day_detail_sync(s: S, day: String) -> Result<DayDetail, String> {
    let m = s.lock().unwrap();
    if m.demo {
        return Ok(Default::default());
    }
    let id = m.report.as_ref().ok_or("No report")?.volume_id.clone();
    drop(m);
    ReportStore::open()
        .and_then(|db| db.detail(&id, &day))
        .map_err(err)
}
#[tauri::command]
async fn check_updates(app: AppHandle, automatic: bool) -> Option<Value> {
    let s = app.state::<Shared>().inner().clone();
    if tauri::async_runtime::spawn_blocking(move || {
        let m = s.lock().unwrap();
        m.demo || automatic && !m.settings.auto_update
    })
    .await
    .ok()?
    {
        return None;
    }
    let _ = app.emit("update-status", "checking");
    let status = tauri::async_runtime::spawn_blocking(|| {
        disk_core::updater::check(env!("CARGO_PKG_VERSION"))
    })
    .await
    .ok()
    .flatten();
    let _ = app.emit("update-status", &status);
    status
}
#[tauri::command]
async fn open_release(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || open_release_sync(app.clone(), app.state()))
        .await
        .map_err(err)?
}
fn open_release_sync(app: AppHandle, s: S) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if s.lock().unwrap().demo {
        return Ok(());
    }
    app.opener()
        .open_url(
            format!(
                "https://github.com/{}/releases/latest",
                disk_core::updater::repository()
            ),
            None::<&str>,
        )
        .map_err(err)
}
fn update(app: &AppHandle) {
    let _ = app.emit("report-updated", ());
}
#[tauri::command]
async fn scan_browser_privacy(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        scan_browser_privacy_sync(app.clone(), app.state())
    })
    .await
    .map_err(err)?
}
fn scan_browser_privacy_sync(app: AppHandle, s: S) -> Result<(), String> {
    let (tree, generation) = {
        let m = s.lock().unwrap();
        if m.demo || m.busy() || m.report.is_none() {
            return Err("No idle scan available".into());
        }
        (m.tree.clone(), m.generation)
    };
    let results = browsers::scan_privacy(&tree.read().unwrap());
    {
        let mut m = s.lock().unwrap();
        if m.busy() || generation != m.generation || !Arc::ptr_eq(&tree, &m.tree) {
            return Err("Scan changed".into());
        }
        replace_browsers(
            Arc::make_mut(m.report.as_mut().ok_or("No report")?),
            results,
        );
        m.privacy_scanned = true;
        m.changed();
        m.publish();
    }
    update(&app);
    Ok(())
}
#[tauri::command]
async fn start_scan(app: AppHandle, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || start_scan_sync(app.clone(), app.state(), path))
        .await
        .map_err(err)?
}
fn start_scan_sync(app: AppHandle, s: S, path: String) -> Result<(), String> {
    begin(app, s, path, false)
}
fn begin(app: AppHandle, s: S, path: String, force: bool) -> Result<(), String> {
    let mut m = s.lock().unwrap();
    if m.busy() {
        return Err("Busy".into());
    }
    if m.demo {
        m.demo();
        update(&app);
        return Ok(());
    }
    let v = volume::current(&path).map_err(err)?;
    let root = if path.is_empty() {
        v.mount_point.clone()
    } else {
        path
    };
    if m.switch(&v.id) && !force && m.live == LiveState::Live {
        drop(m);
        update(&app);
        return Ok(());
    }
    m.cancel.stop();
    m.cancel = CancelToken::default();
    m.generation += 1;
    let generation = m.generation;
    let c = m.cancel.clone();
    m.phase = ScanPhase::Loading;
    m.live = LiveState::CatchingUp;
    let state = s.inner().clone();
    drop(m);
    thread::spawn(move || {
        let progress = |phase: ScanPhase| {
            state.lock().unwrap().phase = phase.clone();
            let _ = app.emit("scan-progress", phase);
        };
        let result: Result<_, String> = (|| {
            let engine = if force {
                disk_core::scanner::scan_best
            } else {
                disk_core::scanner::resume
            };
            let t = engine(&root, &v.id, &c, &|files, bytes| {
                progress(ScanPhase::Scanning { files, bytes })
            })
            .map_err(err)?;
            progress(ScanPhase::Recognizing {
                message: "识别中 / Recognizing".into(),
            });
            let vol = volume::current(&root).map_err(err)?;
            if vol.id != v.id {
                return Err("Volume changed".into());
            }
            let r = report(&t, vol);
            ReportStore::open()
                .and_then(|db| db.save(&r, &t))
                .map_err(err)?;
            Ok((r, Arc::new(RwLock::new(t))))
        })();

        let (r, tree) = match result {
            Ok(pair) => pair,
            Err(e) => {
                {
                    let mut m = state.lock().unwrap();
                    m.phase = ScanPhase::Idle;
                    m.live = LiveState::Off;
                }
                let _ = app.emit("scan-error", e);
                update(&app);
                return;
            }
        };
        {
            let mut m = state.lock().unwrap();
            if m.generation != generation {
                return;
            }
            m.phase = ScanPhase::Idle;
            m.tree = tree.clone();
            m.set(r);
            m.publish();
            m.live = LiveState::Live
        }
        update(&app);
        LiveIndex::run_throttled(tree.clone(), c, |save| {
            if let Ok(vol) = volume::current(&root) {
                if vol.id != v.id {
                    return;
                }
                let r = {
                    let t = tree.read().unwrap();
                    let r = report(&t, vol);
                    if save {
                        let _ = ReportStore::open().and_then(|db| db.save(&r, &t));
                    }
                    r
                };
                let mut m = state.lock().unwrap();
                let active = Arc::ptr_eq(&tree, &m.tree);
                let slot = if active {
                    Some(&mut *m)
                } else {
                    m.parked.get_mut(&v.id)
                };
                if let Some(p) = slot {
                    if generation == p.generation && Arc::ptr_eq(&tree, &p.tree) {
                        let mut r = r;
                        // Keep the explicitly requested counts in memory only.
                        if p.privacy_scanned {
                            if let Some(old) = &p.report {
                                for x in old.things.iter().filter(|x| x.kind == ThingKind::Browser)
                                {
                                    let records = x.items.iter().filter(|i| i.tier == Tier::Erase);
                                    if let Some(current) =
                                        r.things.iter_mut().find(|b| b.id == x.id)
                                    {
                                        current.items.extend(records.cloned());
                                    } else if records.clone().next().is_some() {
                                        let mut row = x.clone();
                                        row.items.retain(|i| i.tier == Tier::Erase);
                                        row.bytes = 0;
                                        row.reclaimable = 0;
                                        r.things.push(row);
                                    }
                                }
                            }
                        }
                        p.report = Some(Arc::new(r));
                        p.changed();
                        if active {
                            p.publish();
                            drop(m);
                            let _ = app.emit("live-update", ());
                        }
                    }
                }
            }
        });
        let mut m = state.lock().unwrap();
        let active = Arc::ptr_eq(&tree, &m.tree);
        let slot = if active {
            Some(&mut *m)
        } else {
            m.parked.get_mut(&v.id)
        };
        if let Some(p) = slot {
            if p.generation == generation && Arc::ptr_eq(&tree, &p.tree) {
                p.live = LiveState::Off;
                if active {
                    update(&app)
                }
            }
        }
    });
    Ok(())
}
#[tauri::command]
async fn rescan_current(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || rescan_current_sync(app.clone(), app.state()))
        .await
        .map_err(err)?
}
fn rescan_current_sync(app: AppHandle, s: S) -> Result<(), String> {
    let path = s
        .lock()
        .unwrap()
        .report
        .as_ref()
        .map(|r| r.root.clone())
        .unwrap_or_default();
    begin(app, s, path, true)
}
#[tauri::command]
async fn toggle_selection(app: AppHandle, id: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || toggle_selection_sync(app.state(), id))
        .await
        .map_err(err)
}
fn toggle_selection_sync(s: S, id: String) -> Value {
    let mut m = s.lock().unwrap();
    if !m.selected.remove(&id) {
        m.selected.insert(id);
    }
    m.selection(true)
}
#[tauri::command]
async fn set_selection_batch(
    app: AppHandle,
    ids: Vec<String>,
    selected: bool,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        set_selection_batch_sync(app.state(), ids, selected)
    })
    .await
    .map_err(err)
}
fn set_selection_batch_sync(s: S, ids: Vec<String>, selected: bool) -> Value {
    let mut m = s.lock().unwrap();
    let mut changed = false;
    for id in ids {
        changed |= if selected {
            m.selected.insert(id)
        } else {
            m.selected.remove(&id)
        };
    }
    m.selection(changed)
}
fn bulk(s: S, kind: Option<ThingKind>, mode: u8) -> Value {
    let mut m = s.lock().unwrap();
    let Some(r) = &m.report else {
        return m.selection(false);
    };
    let ids: Vec<_> = r
        .things
        .iter()
        .filter(|x| kind.as_ref().is_none_or(|k| *k == x.kind))
        .flat_map(|x| {
            if mode == 0 {
                x.items.iter().map(|i| i.id.clone()).collect()
            } else {
                Planner::bulk_items(std::slice::from_ref(x))
            }
        })
        .collect();
    let mut changed = false;
    for id in ids {
        changed |= if mode == 0 || mode == 2 && m.selected.contains(&id) {
            m.selected.remove(&id)
        } else {
            m.selected.insert(id)
        };
    }
    m.selection(changed)
}
#[tauri::command]
async fn select_all(app: AppHandle, kind: Option<ThingKind>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || select_all_sync(app.state(), kind))
        .await
        .map_err(err)
}
fn select_all_sync(s: S, kind: Option<ThingKind>) -> Value {
    bulk(s, kind, 1)
}
#[tauri::command]
async fn deselect_all(app: AppHandle, kind: Option<ThingKind>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || deselect_all_sync(app.state(), kind))
        .await
        .map_err(err)
}
fn deselect_all_sync(s: S, kind: Option<ThingKind>) -> Value {
    bulk(s, kind, 0)
}
#[tauri::command]
async fn invert_selection(app: AppHandle, kind: Option<ThingKind>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || invert_selection_sync(app.state(), kind))
        .await
        .map_err(err)
}
fn invert_selection_sync(s: S, kind: Option<ThingKind>) -> Value {
    bulk(s, kind, 2)
}
#[tauri::command]
async fn start_clean(app: AppHandle, item_ids: Vec<String>, estimate: u64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        start_clean_sync(app.clone(), app.state(), item_ids, estimate)
    })
    .await
    .map_err(err)?
}
fn start_clean_sync(
    app: AppHandle,
    s: S,
    item_ids: Vec<String>,
    estimate: u64,
) -> Result<(), String> {
    let (report, selected, demo, generation) = {
        let m = s.lock().unwrap();
        if m.busy() {
            return Err("Busy".into());
        }
        (
            m.report.clone().ok_or("No report")?,
            m.selected.clone(),
            m.demo,
            m.generation,
        )
    };
    let plan = verified_plan(&report, &selected, demo, &item_ids, estimate)?;
    let mut m = s.lock().unwrap();
    if m.busy()
        || m.generation != generation
        || !m.report.as_ref().is_some_and(|r| Arc::ptr_eq(r, &report))
        || m.selected != selected
        || m.cached_plan != plan
    {
        return Err("Plan changed".into());
    }
    m.cancel.stop();
    m.generation += 1;
    m.live = LiveState::Off;
    m.cancel = CancelToken::default();
    let c = m.cancel.clone();
    let demo = m.demo;
    let state = s.inner().clone();
    m.run = Some(Default::default());
    thread::spawn(move || {
        execute(plan, &c, demo, |run| {
            state.lock().unwrap().run = Some(run.clone());
            let _ = app.emit("clean-progress", run);
        });
    });
    Ok(())
}
#[tauri::command]
async fn stop_clean(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || stop_clean_sync(app.state()))
        .await
        .map_err(err)
}
fn stop_clean_sync(s: S) {
    let m = s.lock().unwrap();
    if m.run.is_some() {
        m.cancel.stop()
    }
}
#[tauri::command]
async fn close_clean_run(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || close_clean_run_sync(app.clone(), app.state()))
        .await
        .map_err(err)?
}
fn close_clean_run_sync(app: AppHandle, s: S) -> Result<(), String> {
    let mut m = s.lock().unwrap();
    if m.run
        .as_ref()
        .is_none_or(|r| r.state == CleanRunState::Running)
    {
        return Err("Busy".into());
    }
    m.run = None;
    m.selected.clear();
    m.cached_plan = CleanPlan::default();
    if m.demo {
        return Ok(());
    }
    drop(m);
    rescan_current_sync(app, s)
}

fn verified_plan(
    report: &Report,
    selected: &HashSet<String>,
    demo: bool,
    ids: &[String],
    estimate: u64,
) -> Result<CleanPlan, String> {
    let plan = Planner::plan(&report.things, selected);
    if plan.items.is_empty() || !matches_preview(&plan, ids, estimate) {
        return Err("Plan changed".into());
    }
    if !demo {
        if !disk_core::scanner::shared::SharedAccounting::verify(&plan.items) {
            return Err("Hard links changed or unreadable. Rescan before cleaning.".into());
        }
        if !volume::current(&report.root).is_ok_and(|v| v.id == report.volume_id) {
            return Err("Volume changed".into());
        }
    }
    Ok(plan)
}
fn matches_preview(plan: &CleanPlan, ids: &[String], estimate: u64) -> bool {
    plan.estimate == estimate && plan.items.iter().map(|i| &i.id).eq(ids)
}
fn allowed(m: &Model, p: &str) -> bool {
    !m.demo
        && m.report.is_some()
        && Path::new(p).is_absolute()
        && (m.index.items.contains_key(p) || m.tree.read().unwrap().find(p).is_some())
}
#[tauri::command]
async fn reveal_in_explorer(app: AppHandle, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || reveal_in_explorer_sync(app.state(), path))
        .await
        .map_err(err)?
}
fn reveal_in_explorer_sync(s: S, path: String) -> Result<(), String> {
    if !allowed(&s.lock().unwrap(), &path) {
        return Err("Unavailable".into());
    }
    shell::reveal(&path)
}
#[tauri::command]
async fn get_treemap_children(app: AppHandle, path: String) -> Result<Vec<Value>, String> {
    tauri::async_runtime::spawn_blocking(move || get_treemap_children_sync(app.state(), path))
        .await
        .map_err(err)
}
fn get_treemap_children_sync(s: S, path: String) -> Vec<Value> {
    let (tree, index, root) = {
        let m = s.lock().unwrap();
        let Some(r) = &m.report else { return vec![] };
        (m.tree.clone(), m.index.clone(), r.root.clone())
    };
    let t = tree.read().unwrap();
    t.find(if path.is_empty() { &root } else { &path })
        .map(|id| children(&t, &index, id, 2))
        .unwrap_or_default()
}
#[tauri::command]
async fn add_file(app: AppHandle, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || add_file_sync(app.state(), path))
        .await
        .map_err(err)?
}
fn add_file_sync(s: S, path: String) -> Result<(), String> {
    let mut m = s.lock().unwrap();
    if m.busy() {
        return Err("Busy".into());
    }
    let b = {
        let t = m.tree.read().unwrap();
        let i = t.find(&path).ok_or("Unknown")?;
        if t.nodes[i].dir || t.nodes[i].flags != 0 {
            return Err("Protected".into());
        }
        t.size(i)
    };
    if !m.demo {
        disk_core::reclaim::guards::Guards::check(&path).map_err(err)?
    }
    let r = Arc::make_mut(m.report.as_mut().ok_or("No report")?);
    let id = path.to_lowercase();
    if !r.things.iter().flat_map(|x| &x.items).any(|i| i.id == id) {
        let label = std::path::Path::new(&path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let i = ReclaimItem {
            id: id.clone(),
            label: label.clone(),
            path: path.clone(),
            bytes: b,
            estimate: b,
            tier: Tier::Yours,
            app: "treemap".into(),
            action: Some(ReclaimAction::Trash { path: path.clone() }),
            ..Default::default()
        };
        r.things.push(Thing {
            id: id.clone(),
            kind: ThingKind::LargeFile,
            title: label,
            path,
            bytes: b,
            reclaimable: b,
            items: vec![i],
            ..Default::default()
        })
    }
    m.selected.insert(id);
    m.changed();
    m.publish();
    Ok(())
}

#[derive(Default)]
struct KindIndex {
    roots: HashMap<PathBuf, ThingKind>,
    items: HashMap<String, ThingKind>,
}
impl KindIndex {
    fn new(report: Option<&Report>) -> Self {
        let mut index = Self::default();
        if let Some(r) = report {
            for x in &r.things {
                if !x.path.is_empty() {
                    index
                        .roots
                        .entry(PathBuf::from(&x.path))
                        .or_insert(x.kind.clone());
                }
                if r.volume_id == "demo" {
                    index
                        .roots
                        .insert(Path::new(&r.root).join(&x.title), x.kind.clone());
                }
                for i in &x.items {
                    index.items.entry(i.path.clone()).or_insert(x.kind.clone());
                }
            }
        }
        index
    }
    fn kind(&self, path: &str) -> Option<&ThingKind> {
        self.items
            .get(path)
            .or_else(|| Path::new(path).ancestors().find_map(|p| self.roots.get(p)))
    }
}
fn children(t: &ScanTree, index: &KindIndex, id: usize, depth: u8) -> Vec<Value> {
    let mut v = vec![];
    let total = t.size(id);
    let mut rest = total;
    let mut ids = t.children(id).to_vec();
    let key = |i: &usize| std::cmp::Reverse(t.size(*i));
    if ids.len() > 60 {
        ids.select_nth_unstable_by_key(60, key);
        ids.truncate(60)
    }
    ids.sort_unstable_by_key(key);
    for j in ids {
        let n = &t.nodes[j];
        if n.bytes == 0 || (rest as u128) * 200 <= total as u128 {
            break;
        }
        let path = t.path(j);
        rest = rest.saturating_sub(n.bytes);
        v.push(json!({"path":path,"name":n.name,"bytes":n.bytes,"kind":index.kind(&path),"dir":n.dir,"children":if depth>1&&n.dir{children(t,index,j,depth-1)}else{vec![]}}))
    }
    if rest > 0 {
        v.push(json!({"name":"Σ","path":t.path(id),"bytes":rest,"aggregate":true,"children":[]}))
    }
    v
}
impl Model {
    fn publish(&self) {
        shell::publish(
            (!self.demo && self.report.is_some()).then(|| (self.index.clone(), self.tree.clone())),
        )
    }
}
static CLOSE_TO_TRAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
pub fn run() {
    let mut m = Model::default();
    if std::env::args().any(|a| a == "--demo") {
        m.demo()
    } else {
        m.settings = std::fs::read(base().join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    CLOSE_TO_TRAY.store(
        m.settings.close_to_tray_destroy_webview,
        std::sync::atomic::Ordering::Relaxed,
    );
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(Arc::new(Mutex::new(m)))
        .register_asynchronous_uri_scheme_protocol("thumb", |_, req, res| {
            let path =
                percent_encoding::percent_decode_str(req.uri().path().trim_start_matches('/'))
                    .decode_utf8_lossy()
                    .into_owned();
            shell::request(path, res);
        })
        .invoke_handler(tauri::generate_handler![
            scan_browser_privacy,
            desktop::open_main,
            desktop::helper_status,
            get_state,
            start_scan,
            rescan_current,
            toggle_selection,
            set_selection_batch,
            select_all,
            deselect_all,
            invert_selection,
            start_clean,
            stop_clean,
            close_clean_run,
            reveal_in_explorer,
            get_treemap_children,
            get_settings,
            update_settings,
            list_volumes,
            load_demo_mode,
            check_updates,
            open_release,
            get_history,
            get_day_detail,
            add_file
        ])
        .setup(desktop::setup)
        .on_window_event(|w, event| match event {
            tauri::WindowEvent::Focused(false) if w.label() == "tray" => {
                let _ = w.hide();
                let _ = w.destroy();
            }
            tauri::WindowEvent::CloseRequested { .. } if w.label() == "main" => {
                if !CLOSE_TO_TRAY.load(std::sync::atomic::Ordering::Relaxed) {
                    w.app_handle().exit(0)
                }
            }
            _ => (),
        })
        .build(tauri::generate_context!())
        .expect("Tauri runtime")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let state = app.state::<Shared>();
                let trees = {
                    let m = state.lock().unwrap();
                    std::iter::once(&*m)
                        .chain(m.parked.values())
                        .filter(|p| !p.demo && p.live == LiveState::Live && !p.busy())
                        .filter_map(|p| {
                            p.cancel.stop();
                            p.report
                                .as_ref()
                                .map(|r| (p.tree.clone(), r.root.clone(), r.volume_id.clone()))
                        })
                        .collect::<Vec<_>>()
                };
                for (tree, root, id) in trees {
                    if let Ok(vol) = volume::current(&root) {
                        if vol.id == id {
                            let t = tree.read().unwrap();
                            let r = report(&t, vol);
                            let _ = ReportStore::open().and_then(|db| db.save(&r, &t));
                        }
                    }
                }
            }
            if let tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit()
            }
        })
}

#[test]
fn independent_volumes_keep_selection() {
    let mut m = Model::default();
    assert!(m.settings.close_to_tray_destroy_webview);
    let mut a = DemoData::report();
    a.volume_id = "a".into();
    m.set(a);
    m.selected = HashSet::from(["one".into()]);
    let first = m.tree.clone();
    assert!(!m.switch("b"));
    let mut b = DemoData::report();
    b.volume_id = "b".into();
    m.set(b);
    m.selected = HashSet::from(["two".into()]);
    assert!(m.switch("a"));
    assert!(Arc::ptr_eq(&m.tree, &first));
    assert!(m.selected.contains("one"));
    assert!(m.switch("b"));
    assert!(!Arc::ptr_eq(&m.tree, &first));
    assert!(m.selected.contains("two"))
}

#[test]
fn treemap_limits_and_conserves_bytes() {
    for (weights, expected) in [((1u64..=150).collect::<Vec<_>>(), 61), (vec![1, 199], 2)] {
        let total = weights.iter().sum();
        let mut tree = ScanTree::default();
        tree.add(
            SmNode {
                name: "root".into(),
                bytes: total,
                dir: true,
                ..Default::default()
            },
            None,
        );
        for bytes in weights {
            tree.add(
                SmNode {
                    name: bytes.to_string(),
                    bytes,
                    ..Default::default()
                },
                Some(0),
            );
        }
        let nodes = children(&tree, &KindIndex::default(), 0, 2);
        assert_eq!(nodes.len(), expected);
        assert_eq!(nodes.last().unwrap()["name"], "Σ");
        let bytes: Vec<_> = nodes.iter().map(|n| n["bytes"].as_u64().unwrap()).collect();
        assert_eq!(bytes.iter().sum::<u64>(), total);
        assert!(bytes[..expected - 1].windows(2).all(|p| p[0] >= p[1]));
    }
}
#[test]
fn ipc_size_independent_of_link_count() {
    let mut item = ReclaimItem {
        shared: Some(vec![Default::default(); 50000]),
        unshared: Some(7),
        ..Default::default()
    };
    let report = Report {
        things: vec![Thing {
            items: vec![item.clone()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let plan = CleanPlan {
        items: vec![std::mem::take(&mut item)],
        estimate: 7,
    };
    let payload = json!({"report":report,"plan":plan}).to_string();
    assert!(payload.len() < 4096 && !payload.contains("shared"));
    assert_eq!(plan.items[0].shared.as_ref().unwrap().len(), 50000);
}
#[test]
fn verified_cleanup_rejects_changed_links() {
    use std::fs;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".cache")
        .join(format!("test-clean-{}", std::process::id()));
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git")
        .current_dir(&root)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    let target = root.join("node_modules");
    fs::create_dir(&target).unwrap();
    let outside = root.join("original");
    fs::write(&outside, b"data").unwrap();
    fs::hard_link(&outside, target.join("link")).unwrap();
    let path = target.to_str().unwrap().to_owned();
    let mut item = ReclaimItem {
        id: "a".into(),
        bytes: 4,
        estimate: 4,
        tier: Tier::Regenerable,
        path: path.clone(),
        action: Some(ReclaimAction::Delete { path }),
        ..Default::default()
    };
    disk_core::scanner::shared::SharedAccounting::inspect(&mut item);
    assert_eq!(item.shared.as_ref().unwrap().len(), 1);
    let root_path = root.to_str().unwrap().to_owned();
    let r = Report {
        volume_id: volume::current(&root_path).unwrap().id,
        root: root_path,
        things: vec![Thing {
            items: vec![item],
            ..Default::default()
        }],
        ..Default::default()
    };
    let selected = HashSet::from(["a".to_owned()]);
    let check = || verified_plan(&r, &selected, false, &["a".into()], 0);
    assert!(verified_plan(&r, &selected, false, &["wrong".into()], 0).is_err());
    fs::hard_link(&outside, root.join("extra")).unwrap();
    assert!(check().unwrap_err().contains("Hard links"));
    fs::remove_file(root.join("extra")).unwrap();
    let result = execute(check().unwrap(), &CancelToken::default(), false, |_| {});
    assert!(!target.exists(), "{result:?}");
    assert_eq!(fs::read(outside).unwrap(), b"data");
    fs::remove_dir_all(root).unwrap();
}
