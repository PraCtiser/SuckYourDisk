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
