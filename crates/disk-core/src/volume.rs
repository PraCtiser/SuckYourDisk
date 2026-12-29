use crate::models::*;
use windows::{core::*, Win32::Storage::FileSystem::*};
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn decode(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|v| *v == 0).next().unwrap())
}
pub fn list() -> Vec<VolumeInfo> {
    unsafe {
        let mut buf = [0; 512];
        let n = GetLogicalDriveStringsW(Some(&mut buf)) as usize;
        buf[..n.min(512)]
            .split(|v| *v == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|s| {
                let mount_point = decode(s);
                let w = wide(&mount_point);
                let p = PCWSTR(w.as_ptr());
                let ty = GetDriveTypeW(p);
                if !matches!(ty, 2 | 3 | 4) {
                    return None;
                }
                let (mut total, mut free) = (0, 0);
                GetDiskFreeSpaceExW(p, None, Some(&mut total), Some(&mut free)).ok()?;
                let (mut label, mut fs, mut guid) = ([0; 256], [0; 64], [0; 64]);
                let _ = GetVolumeInformationW(p, Some(&mut label), None, None, None, Some(&mut fs));
                let id = if GetVolumeNameForVolumeMountPointW(p, &mut guid).is_ok() {
                    decode(&guid)
                } else {
                    mount_point.clone()
                };
                let is_system = mount_point.eq_ignore_ascii_case(&format!(
                    "{}\\",
                    std::env::var("SystemDrive").unwrap_or("C:".into())
                ));
                Some(VolumeInfo {
                    id,
                    name: decode(&label),
                    mount_point,
                    fs_type: decode(&fs),
                    total,
                    free,
                    used: total.saturating_sub(free),
                    is_removable: ty == 2,
                    is_system,
                })
            })
            .collect()
    }
}
pub fn current(path: &str) -> anyhow::Result<VolumeInfo> {
    if let Some(unc) = path.strip_prefix(r"\\") {
        let mut parts = unc.split('\\');
        if let (Some(host), Some(share)) = (parts.next(), parts.next()) {
            anyhow::ensure!(!matches!(host, "." | "?") && !host.is_empty() && !share.is_empty());
            let root = format!(r"\\{host}\{share}\");
            let (mut total, mut free) = (0, 0);
            unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(wide(&root).as_ptr()),
                    None,
                    Some(&mut total),
                    Some(&mut free),
                )?
            };
            return Ok(VolumeInfo {
                id: root.clone(),
                mount_point: root,
                fs_type: "SMB".into(),
                free,
                total,
                used: total.saturating_sub(free),
                ..Default::default()
            });
        }
    }
    list()
        .into_iter()
        .find(|v| {
            if path.is_empty() {
                v.is_system
            } else {
                path.to_lowercase()
                    .starts_with(&v.mount_point.to_lowercase())
            }
        })
        .ok_or_else(|| anyhow::anyhow!("Volume unavailable"))
}

// Unknown or spanned volumes force serial scheduling for the batch.
pub fn physical_disk(root: &str) -> Option<u32> {
    use std::{os::windows::fs::OpenOptionsExt, os::windows::io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        System::{Ioctl::VOLUME_DISK_EXTENTS, IO::DeviceIoControl},
    };
    let drive = root.strip_suffix('\\')?;
    if drive.len() != 2 || !drive.ends_with(':') {
        return None;
    }
    let f = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .open(format!(r"\\.\{drive}"))
        .ok()?;
    let mut ext = VOLUME_DISK_EXTENTS::default();
    let mut bytes = 0;
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            std::ptr::null(),
            0,
            (&raw mut ext).cast(),
            std::mem::size_of_val(&ext) as u32,
            &mut bytes,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && ext.NumberOfDiskExtents == 1).then_some(ext.Extents[0].DiskNumber)
}
