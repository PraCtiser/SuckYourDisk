use super::walker::*;
use crate::{live::usn::*, tree::*};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use windows_sys::Win32::{Foundation::ERROR_HANDLE_EOF, System::Ioctl::*};
#[derive(Debug, Serialize, Deserialize)]
pub struct Index {
    pub cursor: Option<Cursor>,
    pub dirs: Vec<(u64, u64, String, u32)>,
}
pub fn enumerate(volume: Volume, cancel: &CancelToken) -> Result<Index> {
    let mut buf = vec![0; 1 << 20];
    ensure!(
        volume.ctl(FSCTL_GET_NTFS_VOLUME_DATA, &(), &mut buf)?
            >= size_of::<NTFS_VOLUME_DATA_BUFFER>()
    );
    let cursor = volume.query().ok().map(|j| j.cursor);
    let mut input = MFT_ENUM_DATA_V0 {
        HighUsn: i64::MAX,
        ..Default::default()
    };
    let mut dirs = Vec::new();
    loop {
        ensure!(!cancel.stopped(), "Cancelled");
        let n = match volume.ctl(FSCTL_ENUM_USN_DATA, &input, &mut buf) {
            Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) => break,
            x => x?,
        };
        let next = records(&buf[..n], |r| {
            let attr = u32::from_le_bytes(r[52..56].try_into()?);
            if attr & 16 != 0 && attr & (CLOUD | 1024) == 0 {
                let len = u16::from_le_bytes(r[56..58].try_into()?) as usize;
                let off = u16::from_le_bytes(r[58..60].try_into()?) as usize;
                ensure!(off >= 60 && off + len <= r.len() && len % 2 == 0);
                let wide = r[off..off + len]
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>();
                if let Ok(name) = String::from_utf16(&wide) {
                    dirs.push((u64at(r, 8), u64at(r, 16), name, attr))
                }
            }
            Ok(())
        })?;
        ensure!(next > input.StartFileReferenceNumber);
        input.StartFileReferenceNumber = next
    }
    Ok(Index { cursor, dirs })
}
// NTFS record 5 is the root. The upper 16 bits carry its sequence number.
// Directory batches also recover secondary names absent from ENUM_USN_DATA.
pub fn build(
    root: &str,
    id: &str,
    index: Index,
    c: &CancelToken,
    notify: &(dyn Fn(u64, u64) + Sync),
) -> Result<ScanTree> {
    let mut children = HashMap::<u64, Vec<_>>::new();
    let mut root_id = None;
    for (frn, parent, name, _) in index.dirs {
        if parent & 0xffffffffffff == 5 {
            root_id = Some(parent)
        }
        if frn != parent
            && name != "."
            && name != ".."
            && !name.is_empty()
            && !name.contains(['\\', '/', ':', '\0'])
        {
            children.entry(parent).or_default().push((frn, name))
        }
    }
    let mut seen = HashSet::new();
    let mut tree = ScanTree {
        volume_id: id.into(),
        journal: index.cursor,
        ..Default::default()
    };
    tree.add(
        SmNode {
            dir: true,
            name: root.into(),
            ..Default::default()
        },
        None,
    );
    let mut stack = vec![(
        root_id.ok_or_else(|| anyhow::anyhow!("Missing root"))?,
        long(root),
        0,
        false,
    )];
    let mut jobs = vec![];
    while let Some((frn, path, i, fold)) = stack.pop() {
        ensure!(seen.insert(frn) && !c.stopped() && path.as_os_str().len() < 32768);
        for (child, name) in children.remove(&frn).unwrap_or_default() {
            let p = path.join(&name);
            let collapse = fold || collapsed(&name);
            let j = if fold {
                i
            } else {
                tree.add(
                    SmNode {
                        dir: true,
                        name,
                        flags: collapse as u32,
                        ..Default::default()
                    },
                    Some(i),
                )
            };
            stack.push((child, p, j, collapse))
        }
        jobs.push((path, i, fold, frn))
    }
    batches(tree, jobs, c, notify)
}

// Read packed directory entries directly from handles. Opening by FRN avoids
// repeated ancestor resolution and never follows a replacement path junction.
use std::{
    fs::File,
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};
pub(super) fn root_hint(root: &str) -> Option<File> {
    if root.len() != 3 {
        return None;
    }
    File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(long(root))
        .ok()
}
pub(super) struct Entry {
    pub name: String,
    pub attr: u32,
    pub modified: u64,
    pub len: u64,
}
pub(super) fn entries(hint: &File, frn: u64) -> io::Result<Vec<Entry>> {
    let mut desc = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as _,
        Type: FileIdType,
        ..Default::default()
    };
    desc.Anonymous.FileId = frn as _;
    let h = unsafe {
        OpenFileById(
            hint.as_raw_handle(),
            &desc,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            7,
            std::ptr::null(),
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let f = unsafe { File::from_raw_handle(h) };
    use std::os::windows::fs::MetadataExt;
    let attr = f.metadata()?.file_attributes();
    if attr & (1024 | CLOUD) != 0 || attr & 16 == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    thread_local! {static BUFFER:std::cell::RefCell<Vec<u64>>=std::cell::RefCell::new(vec![0;8192]);}
    BUFFER.with_borrow_mut(|buf| {
        let mut result = vec![];
        loop {
            let n = buf.len() * 8;
            if unsafe {
                GetFileInformationByHandleEx(
                    h,
                    FileIdExtdDirectoryInfo,
                    buf.as_mut_ptr().cast(),
                    n as _,
                )
            } == 0
            {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    return Ok(result);
                }
                return Err(e);
            }
            let data = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n) };
            let mut off = 0;
            loop {
                if off + size_of::<FILE_ID_EXTD_DIR_INFO>() > n {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let info = unsafe {
                    data.as_ptr()
                        .add(off)
                        .cast::<FILE_ID_EXTD_DIR_INFO>()
                        .read_unaligned()
                };
                let pos = off + std::mem::offset_of!(FILE_ID_EXTD_DIR_INFO, FileName);
                let len = info.FileNameLength as usize;
                if pos + len > n || len % 2 != 0 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let name = String::from_utf16(unsafe {
                    std::slice::from_raw_parts(data.as_ptr().add(pos).cast::<u16>(), len / 2)
                })
                .map_err(|_| io::ErrorKind::InvalidData)?;
                if name != "." && name != ".." {
                    result.push(Entry {
                        name,
                        attr: info.FileAttributes,
                        modified: info.LastWriteTime as _,
                        len: info.EndOfFile.max(0) as _,
                    })
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                off += info.NextEntryOffset as usize;
            }
        }
    })
}

#[test]
fn packed_directory_by_real_frn() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mount = crate::volume::current(root.to_str().unwrap()).unwrap();
    if mount.fs_type != "NTFS" {
        return;
    }
    let dir = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .unwrap();
    let mut info = FILE_ID_INFO::default();
    assert_ne!(
        unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                size_of_val(&info) as _,
            )
        },
        0
    );
    let id = u64::from_le_bytes(info.FileId.Identifier[..8].try_into().unwrap());
    let entries = entries(&root_hint(&mount.mount_point).unwrap(), id).unwrap();
    assert_eq!(
        entries.iter().find(|e| e.name == "Cargo.toml").unwrap().len,
        root.join("Cargo.toml").metadata().unwrap().len()
    );
}
