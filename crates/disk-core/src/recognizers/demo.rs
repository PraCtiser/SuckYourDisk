use super::*;
impl DemoData {
    pub fn report() -> Report {
        use ThingKind::*;
        use Tier::*;
        let g = 1 << 30;
        let mut things = vec![];
        for (k, name, rel, b, tier, hint) in [
            (
                Project,
                "orbit-web",
                r"Dev\orbit-web\node_modules",
                12,
                Regenerable,
                "pnpm install",
            ),
            (
                Media,
                "Film • 042",
                r"Videos\Frames",
                7,
                Yours,
                "Recycle Bin",
            ),
            (
                DevCache,
                "uv",
                r"AppData\Local\uv\cache",
                6,
                Lossless,
                "uv cache prune",
            ),
            (
                Model,
                "Llama 3",
                r".ollama\models",
                24,
                Yours,
                "ollama pull",
            ),
            (
                LargeFile,
                "Windows.iso",
                r"Downloads\Windows.iso",
                5,
                Yours,
                "Recycle Bin",
            ),
            (
                App,
                "Visual Studio",
                "Visual Studio",
                18,
                Guide,
                "Settings → Apps",
            ),
            (
                AppData,
                "WeChat",
                "WeChat Files",
                11,
                Guide,
                "Settings → Storage",
            ),
            (Browser, "Edge", "Edge", 4, Guide, "Settings → Privacy"),
            (System, "Windows", "Windows", 52, Guide, "Storage Sense"),
        ] {
            let p = format!(r"C:\Users\Alex\{rel}");
            let mut i = item(name, &p, b * g, tier, hint);
            i.preselected = matches!(k, Project | DevCache);
            if k == DevCache {
                i.action = Some(ReclaimAction::Command {
                    program: "uv".into(),
                    args: vec!["cache".into(), "prune".into()],
                    cwd: String::new(),
                    label: hint.into(),
                    target_paths: vec![p.clone()],
                })
            }
            let mut x = thing(k, name, &p, b * g, vec![i]);
            if x.kind == Project {
                x.detail = "sleeping".into()
            }
            if matches!(x.kind, App | Browser) {
                let mut c = item("cache", &format!(r"{p}\Cache"), g, Regenerable, "");
                c.app = "cache".into();
                let mut other = if x.kind == App {
                    x.detail = "idle >90d".into();
                    let mut u = item("uninstall", &p, b * g, Yours, "");
                    u.app = "uninstall".into();
                    u.covers.push(c.id.clone());
                    u
                } else {
                    let mut h = item("urls", &format!(r"{p}\History"), 0, Erase, "");
                    h.records = 3182;
                    h
                };
                other.action = Some(ReclaimAction::Compound { actions: vec![] });
                c.action = other.action.clone();
                x.items = vec![c, other];
                x.reclaimable = if x.kind == App { b * g } else { g };
            }
            things.push(x)
        }
        Report {
            root: r"C:\".into(),
            volume_id: "demo".into(),
            volume: VolumeInfo {
                id: "demo".into(),
                mount_point: r"C:\".into(),
                name: "Studio".into(),
                total: 512 * g,
                used: 386 * g,
                free: 126 * g,
                is_system: true,
                fs_type: "NTFS".into(),
                ..Default::default()
            },
            things,
            user_files: 247 * g,
            logical_bytes: 386 * g,
            scanned_bytes: 386 * g,
            scanned_files: 1416500,
            ..Default::default()
        }
    }
}
