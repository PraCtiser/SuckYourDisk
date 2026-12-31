use crate::{activity::*, models::*, scanner::walker::local, tree::*};
use std::{collections::HashSet, path::Path};
mod app_data;
pub mod apps;
pub mod browsers;
mod demo;
mod dev_cache;
mod large_files;
pub mod media_frames;
mod models;
mod project;
mod system;
pub struct Planner;
impl Planner {
    pub fn bulk_items(ts: &[Thing]) -> Vec<String> {
        ts.iter()
            .flat_map(|t| &t.items)
            .filter(|i| {
                i.action.is_some()
                    && i.app != "uninstall"
                    && i.covers.is_empty()
                    && !matches!(i.tier, Tier::Erase | Tier::Guide)
            })
            .map(|i| i.id.clone())
            .collect()
    }
    pub fn plan(ts: &[Thing], selected: &HashSet<String>) -> CleanPlan {
        let mut items: Vec<_> = ts
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| selected.contains(&i.id) && i.tier != Tier::Guide && i.action.is_some())
            .cloned()
            .collect();
        let covered: HashSet<_> = items.iter().flat_map(|i| i.covers.clone()).collect();
        items.sort_by_key(|i| i.path.len());
        let mut seen = HashSet::new();
        let mut paths = HashSet::new();
        items.retain(|i| {
            let p = i.path.to_lowercase();
            !covered.contains(&i.id)
                && seen.insert(i.id.clone())
                && (matches!(
                    i.action,
                    Some(
                        ReclaimAction::Browser { .. }
                            | ReclaimAction::Application { .. }
                            | ReclaimAction::Frames { .. }
                    )
                ) || p.is_empty()
                    || (!Path::new(&p).ancestors().any(|a| paths.contains(a))
                        && paths.insert(std::path::PathBuf::from(p))))
        });
        for i in &mut items {
            if !matches!(
                i.action,
                Some(
                    ReclaimAction::Browser { .. }
                        | ReclaimAction::Application { .. }
                        | ReclaimAction::Frames { .. }
                )
            ) {
                crate::scanner::shared::SharedAccounting::inspect(i)
            }
        }
        crate::scanner::shared::SharedAccounting::apply(&mut items);
        CleanPlan {
            estimate: items.iter().map(|i| i.estimate).sum(),
            items,
        }
    }
}
fn item(label: &str, p: &str, b: u64, tier: Tier, restore: &str) -> ReclaimItem {
    let path = p.to_string();
    let action = match tier {
        Tier::Guide => None,
        Tier::Yours => Some(ReclaimAction::Trash { path: path.clone() }),
        _ => Some(ReclaimAction::Delete { path: path.clone() }),
    };
    ReclaimItem {
        id: p.to_lowercase(),
        label: label.into(),
        path,
        bytes: b,
        estimate: if action.is_some() { b } else { 0 },
        tier,
        restore: restore.into(),
        action,
        ..Default::default()
    }
}
fn thing(k: ThingKind, label: &str, p: &str, b: u64, items: Vec<ReclaimItem>) -> Thing {
    Thing {
        id: format!("{k:?}:{p}"),
        kind: k,
        title: label.into(),
        path: p.into(),
        bytes: b,
        reclaimable: items.iter().map(|i| i.estimate).sum(),
        items,
        ..Default::default()
    }
}
fn known(
    t: &ScanTree,
    out: &mut Vec<Thing>,
    k: ThingKind,
    label: &str,
    p: &str,
    tier: Tier,
    hint: &str,
) {
    if let Some(i) = t.find(p) {
        if t.size(i) > 0 {
            let mut a = item(label, p, t.size(i), tier, hint);
            a.reason = hint.into();
            if a.tier != Tier::Guide && a.action.is_some() {
                crate::scanner::shared::SharedAccounting::from_tree(t, i, &mut a)
            }
            out.push(thing(k, label, p, t.size(i), vec![a]))
        }
    }
}
pub fn replace_browsers(r: &mut Report, browsers: Vec<Thing>) {
    r.things.retain(|x| x.kind != ThingKind::Browser);
    r.things.extend(browsers);
    r.things.sort_by_key(|x| std::cmp::Reverse(x.bytes));
}

pub fn report(t: &ScanTree, v: VolumeInfo) -> Report {
    report_with_activity(t, v, ActivityIndex::load)
}

pub(crate) fn is_project(n: &SmNode) -> bool {
    n.dir && n.marks & 4095 != 0
}

pub fn report_with_activity(
    t: &ScanTree,
    v: VolumeInfo,
    load: impl FnOnce() -> ActivityIndex,
) -> Report {
    let mut things = vec![];
    dev_cache::collect(t, &mut things);
    models::collect(t, &mut things);
    app_data::collect(t, &mut things);
    system::collect(t, &mut things, &v);
    apps::collect(t, &mut things);
    browsers::collect(t, &mut things);
    let a = std::cell::LazyCell::new(load);
    for (i, n) in t.nodes.iter().enumerate() {
        if n.dir && n.files >= 24 && n.marks & SM_M_IMAGE_SEQUENCE != 0 {
            things.extend(media_frames::scan(Path::new(&t.path(i))))
        }
        if is_project(n) {
            project::collect(t, i, &a, &mut things)
        }
    }
    large_files::collect(t, &mut things);
    things.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    let n = &t.nodes[0];
    let mut roots = HashSet::new();
    let mut bytes = 0;
    for x in &things {
        if x.kind == ThingKind::App && x.path == n.name {
            bytes += x.bytes;
            continue;
        }
        if !x.path.is_empty() && !Path::new(&x.path).ancestors().any(|p| roots.contains(p)) {
            roots.insert(std::path::PathBuf::from(&x.path));
            bytes += x.bytes
        }
    }
    let applications = things
        .iter()
        .filter(|x| x.kind == ThingKind::App)
        .map(|x| x.bytes)
        .sum();
    Report {
        engine: t.engine,
        created_at: chrono::Utc::now().timestamp(),
        volume_id: v.id.clone(),
        volume: v,
        things,
        user_files: n.bytes.saturating_sub(bytes),
        applications,
        scanned_files: n.files,
        logical_bytes: n.logical,
        scanned_bytes: n.bytes,
        denied_dirs: t.denied,
        root: n.name.clone(),
    }
}
