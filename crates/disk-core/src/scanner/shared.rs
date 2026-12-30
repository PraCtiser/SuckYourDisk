use crate::models::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::*;
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    volume: [u8; 8],
    id: [u8; 16],
    pub(crate) links: u32,
    bytes: u64,
    count: u32,
}
pub fn directory_id(p: &Path) -> Option<u64> {
    let f = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & 1024 != 0
    {
        return None;
    }
    Some((info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64).filter(|id| *id != 0)
}
pub fn identity(p: &Path) -> std::io::Result<Link> {
    let f = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)?;
    let mut id = FILE_ID_INFO::default();
    let mut info = FILE_STANDARD_INFO::default();
    unsafe {
        if GetFileInformationByHandleEx(
            f.as_raw_handle(),
            FileStandardInfo,
            (&mut info as *mut FILE_STANDARD_INFO).cast(),
            size_of_val(&info) as _,
        ) == 0
            || (info.NumberOfLinks > 1
                && GetFileInformationByHandleEx(
                    f.as_raw_handle(),
                    FileIdInfo,
                    (&mut id as *mut FILE_ID_INFO).cast(),
                    size_of_val(&id) as _,
                ) == 0)
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(Link {
        volume: id.VolumeSerialNumber.to_le_bytes(),
        id: id.FileId.Identifier,
        links: info.NumberOfLinks,
        bytes: if info.NumberOfLinks > 1 && f.metadata()?.file_attributes() & 0xa00 != 0 {
            info.AllocationSize
        } else {
            info.EndOfFile
        }
        .max(0) as _,
        count: 1,
    })
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Summary {
    shared: Vec<Link>,
    unknown: u64,
}
pub struct SharedAccounting;
impl SharedAccounting {
    pub fn inspect(i: &mut ReclaimItem) {
        if i.shared.is_some() || i.path.is_empty() || i.action.is_none() {
            return;
        }
        let p = super::walker::long(&i.path);
        if !super::walker::local(&p) {
            return;
        }
        Self::assign(i, Self::measure(&p))
    }
    pub fn from_tree(tree: &crate::tree::ScanTree, node: usize, i: &mut ReclaimItem) {
        let mut cache = tree.accounting.lock().unwrap();
        let summary = cache.entry(node).or_insert_with(|| {
            let p = super::walker::long(&i.path);
            if super::walker::local(&p) {
                Self::measure(&p)
            } else {
                Summary {
                    unknown: i.bytes,
                    ..Default::default()
                }
            }
        });
        if i.action.is_none() {
            let held: u64 = summary
                .shared
                .iter()
                .filter(|l| l.count < l.links)
                .map(|l| l.bytes)
                .sum();
            if held > 0 {
                i.warnings.push(format!(
                    "硬链接 · {held} B 仍由其他路径引用 / still linked elsewhere"
                ))
            }
            return;
        }
        Self::assign(i, summary.clone())
    }
    fn measure(p: &Path) -> Summary {
        let mut groups = BTreeMap::new();
        let mut unknown = 0u64;
        for entry in walkdir::WalkDir::new(p)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.metadata()
                    .is_ok_and(|m| m.file_attributes() & (1024 | super::walker::CLOUD) == 0)
            })
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            match identity(entry.path()) {
                Ok(l) if l.links > 1 => {
                    let k = (l.volume, l.id);
                    groups
                        .entry(k)
                        .and_modify(|x: &mut Link| x.count += 1)
                        .or_insert(l);
                }
                Err(_) => unknown += entry.metadata().map(|m| m.len()).unwrap_or(0),
                _ => (),
            }
        }
        Summary {
            shared: groups.into_values().collect(),
            unknown,
        }
    }
    fn assign(i: &mut ReclaimItem, Summary { shared, unknown }: Summary) {
        if unknown > 0 {
            i.estimate_is_lower_bound = true;
            i.warnings
                .push(format!("无法核验 / Unverified: {unknown} B"))
        }
        i.unshared = Some(
            i.estimate
                .saturating_sub(unknown)
                .saturating_sub(shared.iter().map(|x| x.bytes * x.count as u64).sum()),
        );
        i.shared = Some(shared);
        Self::apply(std::slice::from_mut(i))
    }
    // Re-read link counts before executing an already previewed selection.
    pub fn verify(items: &[ReclaimItem]) -> bool {
        items.iter().all(|i| {
            if i.shared.is_none() {
                return true;
            }
            let p = super::walker::long(&i.path);
            if !super::walker::local(&p) {
                return false;
            }
            let now = Self::measure(&p);
            now.unknown == 0 && Some(&now.shared) == i.shared.as_ref()
        })
    }
    pub fn apply(items: &mut [ReclaimItem]) {
        let mut groups = BTreeMap::new();
        for (index, i) in items.iter_mut().enumerate() {
            if let Some(b) = i.unshared {
                i.estimate = b
            }
            i.warnings.retain(|w| !w.starts_with("硬链接 · "));
            for l in i.shared.iter().flatten() {
                let g = groups
                    .entry((l.volume, l.id))
                    .or_insert((0, 0, l.bytes, vec![]));
                g.1 = g.1.max(l.links);
                if !matches!(i.action, Some(ReclaimAction::Command { .. })) {
                    g.0 += l.count
                }
                g.3.push(index)
            }
        }
        let mut held = vec![0; items.len()];
        for (_, (count, total, bytes, owners)) in groups {
            if count == total {
                items[*owners.last().unwrap()].estimate += bytes
            } else {
                for j in owners {
                    held[j] += bytes
                }
            }
        }
        for (i, n) in items.iter_mut().zip(held) {
            if n > 0 {
                i.warnings.push(format!(
                    "硬链接 · {n} B 仍由其他路径引用 / still linked elsewhere"
                ))
            }
        }
    }
}
