use super::*;
pub fn collect(t: &ScanTree, out: &mut Vec<Thing>) {
    let mut entries = vec![];
    for (name, rel) in [
        ("WeChat", r"Documents\WeChat Files"),
        ("WeChat", r"Documents\xwechat_files"),
        ("QQ", r"Documents\Tencent Files"),
        ("QQ", r"Documents\Tencent Files\nt_qq"),
        ("Feishu", r"AppData\Local\Lark"),
        ("DingTalk", r"AppData\Roaming\DingTalk"),
        ("Chrome", r"AppData\Local\Google\Chrome\User Data"),
        ("Edge", r"AppData\Local\Microsoft\Edge\User Data"),
        ("Notion", r"AppData\Roaming\Notion"),
        (
            "Apple MobileSync",
            r"AppData\Roaming\Apple Computer\MobileSync\Backup",
        ),
        ("Apple MobileSync", r"Apple\MobileSync\Backup"),
    ] {
        entries.push((name, format!(r"{}\{}", home(), rel)))
    }
    let cfg =
        Path::new(&home()).join(r"AppData\Roaming\Tencent\WeChat\All Users\config\3ebffe94.ini");
    if local(&cfg) {
        if let Ok(s) = std::fs::read_to_string(cfg) {
            entries.push(("WeChat", format!(r"{}\WeChat Files", s.trim())))
        }
    }
    for (name, p) in entries {
        if out.iter().any(|x| Path::new(&p).starts_with(&x.path)) {
            continue;
        }
        let browser = matches!(name, "Chrome" | "Edge");
        if browser {
            continue;
        }
        known(
            t,
            out,
            ThingKind::AppData,
            name,
            &p,
            Tier::Guide,
            match name {
                "Chrome" | "Edge" => "设置 → 隐私 → 清除浏览数据 / Privacy → Clear browsing data",
                "Apple MobileSync" => "Apple Devices → 管理备份 / Manage backups",
                "Notion" => "帮助 → 故障排除 → 重置 / Help → Troubleshooting → Reset",
                _ => "应用设置 → 存储空间 → 管理缓存 / Settings → Storage → Manage cache",
            },
        )
    }
}
