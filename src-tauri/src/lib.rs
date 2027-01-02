mod login;
mod multi;
use multi::*;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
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
struct AppState {
    slots: std::collections::BTreeMap<String, Slot>,
    scope: String,
    revision: u64,
    affected: Vec<String>,
    demo: bool,
    privacy_scanned: bool,
    report: Option<Arc<Report>>,
    tree: Arc<RwLock<ScanTree>>,
    cached_plan: Arc<CleanPlan>,
    index: Arc<KindIndex>,
    selected: HashSet<String>,
    settings: Settings,
    phase: ScanPhase,
    live: LiveState,
    cancel: CancelToken,
    run: Option<CleanRunSnapshot>,
    generation: u64,
}
impl AppState {
    // Exit must be able to cancel tasks even while a planner owns the state lock.
    fn register_tasks(&self) {
        let mut tasks = TASKS.lock().unwrap();
        *tasks = std::iter::once(self.cancel.clone())
            .chain(self.slots.values().map(|p| p.cancel.clone()))
            .collect();
        if EXITING.load(SeqCst) {
            self.stop()
        }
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
        self.stop();
        self.slots.clear();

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
        self.revision += 1;
        self.index = Arc::new(KindIndex::new(self.report.as_deref()));
        self.cached_plan = Arc::new(self.plan());
    }
    fn selection(&mut self, changed: bool) -> Value {
        if changed {
            self.cached_plan = Arc::new(self.plan());
        }
        json!({"selected":self.selected,"plan":self.cached_plan.as_ref()})
    }
    fn plan(&self) -> CleanPlan {
        self.report
            .as_ref()
            .map(|r| Planner::plan(&r.things, &self.selected))
            .unwrap_or_default()
    }
    fn busy(&self) -> bool {
        EXITING.load(SeqCst) || self.run.is_some() || self.phase != ScanPhase::Idle
    }
}
type Shared = Arc<Mutex<AppState>>;
type S<'a> = State<'a, Shared>;
#[tauri::command]
async fn get_state(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || get_state_sync(app.state()))
        .await
        .map_err(err)
}
fn get_state_sync(s: S) -> Value {
    let m = s.lock().unwrap();
    let volumes: Vec<_> = m
        .slots
        .values()
        .filter_map(|p| {
            let r = p.report.as_ref()?;
            Some(json!({"volume":r.volume,"files":r.scanned_files,"live":p.live,"engine":r.engine}))
        })
        .collect();
    let (privacy, revision, scope, has_report, selected, plan, demo, live, phase, run) = (
        m.privacy_scanned,
        m.revision,
        m.scope.clone(),
        m.report.is_some(),
        m.selected.clone(),
        m.cached_plan.clone(),
        m.demo,
        m.live.clone(),
        m.phase.clone(),
        m.run.clone(),
    );
    drop(m);
    json!({
            "privacyScanned":privacy,
            "revision":revision,
            "scope":scope,
            "volumes":volumes,
            "hasReport":has_report,
            "selected":selected,
            "plan":plan.as_ref(),
            "demo":demo,
            "live":live,
            "phase":phase,
            "run":run
    })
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
    m.stop();
    if enabled {
        m.demo()
    } else {
        let settings = m.settings.clone();
        let generation = m.generation + 1;
        *m = AppState {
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
    let ids = m.ids();
    drop(m);
    let db = ReportStore::open().map_err(err)?;
    let mut days_map = std::collections::BTreeMap::<String, (DayPoint, usize)>::new();
    for id in &ids {
        for x in db.history(id, days).map_err(err)? {
            let (p, n) = days_map.entry(x.day.clone()).or_default();
            *n += 1;
            p.day = x.day;
            p.used += x.used;
            p.free += x.free;
            p.project += x.project;
            p.media += x.media;
            p.model += x.model;
            p.app_data += x.app_data;
            p.dev_cache += x.dev_cache;
        }
    }
    Ok(days_map
        .into_values()
        .filter(|(_, n)| *n == ids.len())
        .map(|(p, _)| p)
        .collect())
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
    let drives: Vec<_> = m
        .visible()
        .map(|p| p.report.as_ref().unwrap().volume.clone())
        .collect();
    drop(m);
    let db = ReportStore::open().map_err(err)?;
    let mut result = DayDetail {
        day: day.clone(),
        ..Default::default()
    };
    // Compare all drives against the same day, even when some were unplugged.
    let mut dates = std::collections::BTreeMap::<String, usize>::new();
    for v in &drives {
        for point in db.history(&v.id, 30).map_err(err)? {
            if point.day < day {
                *dates.entry(point.day).or_default() += 1;
            }
        }
    }
    result.previous_day = dates
        .into_iter()
        .rev()
        .find(|(_, n)| *n == drives.len())
        .map(|(date, _)| date);
    for v in &drives {
        let mut d = if drives.len() == 1 {
            db.detail(&v.id, &day)
        } else {
            db.detail_since(&v.id, &day, result.previous_day.clone())
        }
        .map_err(err)?;
        if drives.len() == 1 {
            result.previous_day = d.previous_day;
        } else {
            for x in &mut d.changes {
                x.thing_id = format!("{}:{}", v.id, x.thing_id);
                x.title = format!("{} · {}", v.mount_point, x.title)
            }
        }
        result.changes.extend(d.changes);
    }
    result
        .changes
        .sort_by_key(|x| std::cmp::Reverse(x.delta.unsigned_abs()));
    Ok(result)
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
    let trees = {
        let m = s.lock().unwrap();
        if m.demo || m.busy() {
            return Err("Busy".into());
        }
        m.visible()
            .map(|p| (p.report.as_ref().unwrap().volume_id.clone(), p.tree.clone()))
            .collect::<Vec<_>>()
    };
    for (id, tree) in trees {
        let results = browsers::scan_privacy(&tree.read().unwrap());
        let mut m = s.lock().unwrap();
        if m.busy() {
            return Err("Busy".into());
        }
        let p = m
            .slots
            .get_mut(&id)
            .filter(|p| Arc::ptr_eq(&tree, &p.tree))
            .ok_or("Scan changed")?;
        replace_browsers(Arc::make_mut(p.report.as_mut().unwrap()), results);
        p.privacy = true;
        m.project();
    }
    update(&app);
    Ok(())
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
    let (report, selected, demo, generation, volumes) = {
        let m = s.lock().unwrap();
        if m.busy() {
            return Err("Busy".into());
        }
        (
            m.report.clone().ok_or("No report")?,
            m.selected.clone(),
            m.demo,
            m.generation,
            m.visible()
                .map(|p| p.report.as_ref().unwrap().volume.clone())
                .collect::<Vec<_>>(),
        )
    };
    let plan = verified_plan(&report, &selected, demo, &item_ids, estimate)?;
    for v in &volumes {
        if !volume::current(&v.mount_point).is_ok_and(|x| x.id == v.id) {
            return Err("Volume changed".into());
        }
    }
    let mut m = s.lock().unwrap();
    if m.busy()
        || m.generation != generation
        || !m.report.as_ref().is_some_and(|r| Arc::ptr_eq(r, &report))
        || m.selected != selected
        || *m.cached_plan != plan
    {
        return Err("Plan changed".into());
    }
    m.affected = m
        .visible()
        .filter(|p| {
            p.report
                .as_ref()
                .unwrap()
                .things
                .iter()
                .flat_map(|x| &x.items)
                .any(|i| item_ids.contains(&i.id))
        })
        .map(|p| p.report.as_ref().unwrap().volume_id.clone())
        .collect();
    for id in &m.affected {
        m.slots[id].cancel.stop()
    }
    m.cancel.stop();
    m.generation += 1;
    m.live = LiveState::Off;
    m.cancel = CancelToken::default();
    m.register_tasks();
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
    let cleaned = std::mem::take(&mut m.cached_plan);
    for i in &cleaned.items {
        m.selected.remove(&i.id);
    }
    if m.demo {
        return Ok(());
    }
    let ids = std::mem::take(&mut m.affected);
    drop(m);
    begin(app, ids, false, false)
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
        if report.volume_id != ALL
            && !volume::current(&report.root).is_ok_and(|v| v.id == report.volume_id)
        {
            return Err("Volume changed".into());
        }
    }
    Ok(plan)
}
fn matches_preview(plan: &CleanPlan, ids: &[String], estimate: u64) -> bool {
    plan.estimate == estimate && plan.items.iter().map(|i| &i.id).eq(ids)
}
fn allowed(m: &AppState, p: &str) -> bool {
    !m.demo
        && m.report.is_some()
        && Path::new(p).is_absolute()
        && m.route(p).is_some_and(|slot| {
            m.index.items.contains_key(p) || slot.tree.read().unwrap().find(p).is_some()
        })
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
    let (tree, index, root) =
        {
            let m = s.lock().unwrap();
            let Some(r) = &m.report else { return vec![] };
            if path == ALL && r.root == ALL {
                let roots = m
                    .visible()
                    .map(|p| (p.report.as_ref().unwrap().root.clone(), p.tree.clone()))
                    .collect::<Vec<_>>();
                let index = m.index.clone();
                drop(m);
                return roots.into_iter().map(|(root,tree)|{
                let t=tree.read().unwrap();
                let subtree=children(&t,&index,0,1);
                json!({"path":root,"name":root,"bytes":t.size(0),"dir":true,"children":subtree})
            }).collect();
            }
            let root = if path.is_empty() {
                r.root.clone()
            } else {
                path.clone()
            };
            let tree = if m.demo {
                m.tree.clone()
            } else if let Some(p) = m.route(&root) {
                p.tree.clone()
            } else {
                return vec![];
            };
            (tree, m.index.clone(), root)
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
    let tree = if m.demo {
        m.tree.clone()
    } else {
        m.route(&path).ok_or("Unknown")?.tree.clone()
    };
    let b = {
        let t = tree.read().unwrap();
        let i = t.find(&path).ok_or("Unknown")?;
        if t.nodes[i].dir || t.nodes[i].flags != 0 {
            return Err("Protected".into());
        }
        t.size(i)
    };
    if !m.demo {
        disk_core::reclaim::guards::Guards::check(&path).map_err(err)?
    }
    let demo = m.demo;
    let target = if demo {
        &mut m.report
    } else {
        &mut m
            .slots
            .values_mut()
            .find(|p| Arc::ptr_eq(&p.tree, &tree))
            .ok_or("Unknown")?
            .report
    };
    let r = Arc::make_mut(target.as_mut().ok_or("No report")?);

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
    if demo {
        m.changed();
        m.publish()
    } else {
        m.project()
    }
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
impl AppState {
    fn ids(&self) -> Vec<String> {
        self.visible()
            .map(|p| p.report.as_ref().unwrap().volume_id.clone())
            .collect()
    }
    fn publish(&self) {
        desktop::wake();
        shell::publish(
            self.visible()
                .map(|p| {
                    (
                        p.report.as_ref().unwrap().root.clone(),
                        (self.index.clone(), p.tree.clone()),
                    )
                })
                .collect(),
        )
    }
}
static CLOSE_TO_TRAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
fn silent_start(args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.skip(1).any(|arg| arg == login::FLAG)
}

#[test]
fn startup_arguments() {
    let parse = |args: &[&str]| silent_start(args.iter().map(std::ffi::OsString::from));
    assert!(parse(&["disk.exe", "--autostart"]));
    assert!(!parse(&["--autostart", "--autostart=false"]));
}

pub fn run() {
    let silent = silent_start(std::env::args_os());
    let Some(instance) = desktop::Instance::acquire(silent) else {
        return;
    };
    let mut m = AppState::default();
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
            multi::start_scan,
            multi::cancel_scan,
            multi::get_volume_report,
            multi::set_scope,
            get_state,
            multi::rescan_current,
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
            login::login_startup,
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
        .setup(move |app| desktop::setup(app, silent, instance))
        .on_window_event(|w, event| match event {
            tauri::WindowEvent::Focused(false) if w.label() == "tray" => {
                let _ = w.hide();
                let _ = w.destroy();
            }
            tauri::WindowEvent::CloseRequested { api, .. }
                if w.label() == "main" && !EXITING.load(SeqCst) && !CLOSE_TO_TRAY.load(SeqCst) =>
            {
                api.prevent_close();
                request_exit(w.app_handle());
            }
            _ => (),
        })
        .build(tauri::generate_context!())
        .expect("Tauri runtime")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
                if !EXITING.load(SeqCst) {
                    api.prevent_exit();
                    if code.is_some() || !CLOSE_TO_TRAY.load(SeqCst) {
                        request_exit(app)
                    }
                }
            }
        })
}

#[test]
fn startup_defaults() {
    let m = AppState::default();
    assert!(m.settings.close_to_tray_destroy_webview);
    assert!(!m.settings.auto_scan);
    let old: Settings = serde_json::from_value(json!({"language":"en"})).unwrap();
    assert!(!old.auto_scan && old.selected_volumes.is_empty());
    let next = Settings {
        auto_scan: true,
        selected_volumes: vec!["a".into(), "b".into()],
        ..old
    };
    let saved: Settings = serde_json::from_value(json!(next)).unwrap();
    assert!(saved.auto_scan);
    assert_eq!(saved.selected_volumes, next.selected_volumes);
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

static TASKS: Mutex<Vec<CancelToken>> = Mutex::new(Vec::new());
static EXITING: AtomicBool = AtomicBool::new(false);
fn request_exit(app: &AppHandle) {
    if EXITING.swap(true, SeqCst) {
        return;
    }
    desktop::stop();
    for w in app.webview_windows().values() {
        let _ = w.hide();
    }
    drop(app.remove_tray_by_id("disk"));
    for token in TASKS.lock().unwrap().iter() {
        token.stop()
    }
    let state = app.state::<Shared>().inner().clone();
    let app = app.clone();
    thread::spawn(move || {
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let pending = {
                let m = state.lock().unwrap_or_else(|e| e.into_inner());
                m.stop();
                m.slots
                    .values()
                    .filter(|p| p.dirty.load(SeqCst))
                    .filter_map(|p| Some((p.durable.clone()?, p.tree.clone(), p.writer.clone())))
                    .collect::<Vec<_>>()
            };
            for (r, t, writer) in pending {
                let _guard = writer.lock().unwrap();
                if let Ok(t) = t.read() {
                    let fresh = report(&t, r.volume.clone());
                    let _ = ReportStore::open().and_then(|db| db.save(&fresh, &t));
                }
            }
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(std::time::Duration::from_millis(1400));
        app.exit(0);
    });
}
