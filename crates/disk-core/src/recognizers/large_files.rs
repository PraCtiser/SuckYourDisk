use super::*;
use std::io::Read;
pub fn collect(t: &ScanTree, out: &mut Vec<Thing>) {
    let h = home().to_lowercase();
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (i, n) in t.nodes.iter().enumerate() {
        if n.dir || n.bytes < 100 << 20 {
            continue;
        }
        let p = t.path(i);
        let lower = p.to_lowercase();
        let rel = if let Ok(rel) = Path::new(&lower).strip_prefix(&h) {
            rel
        } else if !t.path(0).to_lowercase().starts_with(
            &std::env::var("SystemDrive")
                .unwrap_or_default()
                .to_lowercase(),
        ) && crate::reclaim::guards::Guards::check(&p).is_ok()
        {
            Path::new(&lower)
        } else {
            continue;
        };
        if rel
            .iter()
            .any(|s| s == "appdata" || s.to_string_lossy().starts_with('.'))
            || out
                .iter()
                .any(|x| !x.path.is_empty() && Path::new(&lower).starts_with(x.path.to_lowercase()))
            || !local(Path::new(&p))
        {
            continue;
        }
        if Path::new(&p)
            .ancestors()
            .skip(1)
            .any(|a| a.join(".git").exists())
            && !crate::reclaim::guards::untracked(&p)
        {
            continue;
        }
        let k = match lower.rsplit('.').next().unwrap() {
            "msi" | "iso" | "msix" => "installer",
            "vhdx" | "vdi" | "vmdk" => "vm",
            "mp4" | "mov" | "mkv" | "avi" => "video",
            "wav" | "mp3" | "flac" => "audio",
            "zip" | "7z" | "gz" | "rar" => "archive",
            "gguf" | "safetensors" | "pth" => "model",
            "exe" | "dll" => "app",
            _ => "other",
        };
        let mut a = item(&n.name, &p, n.bytes, Tier::Yours, "Recycle Bin / 回收站");
        let mut s = String::new();
        if let Ok(f) = std::fs::File::open(format!("{p}:Zone.Identifier")) {
            let _ = f.take(8192).read_to_string(&mut s);
            a.reason = s
                .lines()
                .find_map(|l| l.strip_prefix("HostUrl="))
                .unwrap_or_default()
                .into()
        }
        crate::scanner::shared::SharedAccounting::from_tree(t, i, &mut a);
        groups.entry(k).or_default().push(a)
    }
    for (k, items) in groups {
        out.push(thing(
            ThingKind::LargeFile,
            k,
            k,
            items.iter().map(|i| i.bytes).sum(),
            items,
        ))
    }
}
