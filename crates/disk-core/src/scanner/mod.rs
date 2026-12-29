pub mod mft;
pub mod shared;
pub mod walker;
use crate::{
    helper_proto::*, live::usn::Volume, models::Engine, store::ReportStore, tree::ScanTree, volume,
};
use anyhow::Result;
use walker::CancelToken;
pub fn scan_best(
    root: &str,
    id: &str,
    c: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
) -> Result<ScanTree> {
    if volume::current(root).is_ok_and(|v| {
        v.id == id && v.mount_point.eq_ignore_ascii_case(root) && v.fs_type == "NTFS"
    }) {
        if let Ok(tree) = try_mft(root, id, c, notify) {
            return Ok(tree);
        }
    }
    anyhow::ensure!(!c.stopped(), "Cancelled");
    walker::scan(root, id, c, notify, &[])
}
pub fn try_mft(
    root: &str,
    id: &str,
    c: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
) -> Result<ScanTree> {
    let index = Volume::open(root)
        .and_then(|v| mft::enumerate(v, c))
        .map(|i| (i, Engine::MftDirect))
        .or_else(|_| {
            anyhow::ensure!(!c.stopped());
            match HelperClient::cancellable(
                PIPE,
                Request::ScanMft {
                    mount_point: root.into(),
                    volume_id: id.into(),
                },
                c,
            )? {
                Response::Mft(i) => Ok((i, Engine::MftHelper)),
                _ => anyhow::bail!("Unavailable"),
            }
        });
    let (index, engine) = index?;
    let mut tree = mft::build(root, id, index, c, notify)?;
    tree.engine = engine;
    Ok(tree)
}
pub fn resume(
    root: &str,
    id: &str,
    c: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
) -> Result<ScanTree> {
    let snapshot = ReportStore::open()?.snapshot(id).ok();
    resume_or_scan(snapshot, root, id, c, notify, crate::live::usn::catch_up)
}
pub fn resume_or_scan(
    snapshot: Option<ScanTree>,
    root: &str,
    id: &str,
    c: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
    replay: impl FnOnce(&mut ScanTree, &CancelToken) -> Result<()>,
) -> Result<ScanTree> {
    if let Some(mut t) = snapshot {
        if !t.nodes.is_empty()
            && t.volume_id == id
            && t.path(0) == root
            && t.journal.is_some()
            && replay(&mut t, c).is_ok()
        {
            return Ok(t);
        }
    }
    scan_best(root, id, c, notify)
}
