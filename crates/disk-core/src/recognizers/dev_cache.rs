use super::*;
pub fn collect(t: &ScanTree, out: &mut Vec<Thing>) {
    for (name, rel, cmd) in [
        ("uv", r"AppData\Local\uv\cache", "uv cache prune"),
        ("npm", r"AppData\Local\npm-cache", "npm cache verify"),
        ("pnpm", r"AppData\Local\pnpm\store", "pnpm store prune"),
        ("bun", r".bun\install\cache", "bun pm cache rm"),
        ("Yarn", r"AppData\Local\Yarn\Cache", "yarn cache clean"),
        ("pip", r"AppData\Local\pip\Cache", "pip cache purge"),
        ("Cargo", r".cargo\registry\cache", ""),
        (
            "NuGet",
            r".nuget\packages",
            "dotnet nuget locals global-packages --clear",
        ),
        ("Gradle", r".gradle\caches", ""),
        ("Maven", r".m2\repository", ""),
        ("Scoop", r"scoop\cache", "scoop cache rm *"),
        ("Winget", r"AppData\Local\Temp\WinGet", ""),
        ("Docker", r"AppData\Local\Docker\wsl\data\ext4.vhdx", ""),
        (
            "Docker",
            r"AppData\Local\Docker\wsl\disk\docker_data.vhdx",
            "",
        ),
    ] {
        let p = format!(r"{}\{}", home(), rel);
        let Some(j) = t.find(&p) else { continue };
        let b = t.size(j);
        if b == 0 {
            continue;
        }
        let docker = name == "Docker";
        let mut i = item(
            name,
            &p,
            b,
            if docker { Tier::Guide } else { Tier::Yours },
            if docker {
                "Docker Desktop → Clean • 清理后需压缩 VHDX 才能回收宿主空间 / Compact VHDX after cleanup"
            } else {
                "Recycle Bin / 回收站"
            },
        );
        if !cmd.is_empty() {
            let mut parts = cmd.split_whitespace();
            i.tier = Tier::Regenerable;
            i.restore = cmd.into();
            i.estimate = 0;
            i.estimate_is_lower_bound = true;
            i.warnings.push(
                "工具按当前配置清理全局缓存，回收量未知 / Global tool cache, savings unknown"
                    .into(),
            );
            i.action = Some(ReclaimAction::Command {
                program: parts.next().unwrap().into(),
                args: parts.map(String::from).collect(),
                cwd: home(),
                label: cmd.into(),
                target_paths: vec![p.clone()],
            })
        }
        crate::scanner::shared::SharedAccounting::from_tree(t, j, &mut i);
        out.push(thing(ThingKind::DevCache, name, &p, b, vec![i]))
    }
}
