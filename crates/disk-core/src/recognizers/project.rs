use super::*;
pub fn collect(t: &ScanTree, id: usize, a: &ActivityIndex, out: &mut Vec<Thing>) {
    let n = &t.nodes[id];
    let m = n.marks;
    let path = t.path(id);
    let (last, source) = a.get(&path, n.modified);
    let sleeping = last > 0 && chrono::Utc::now().timestamp() - last > 2592000;
    let mut items = vec![];
    for &j in &n.children {
        let c = &t.nodes[j];
        if !c.dir || c.bytes == 0 || c.flags & !1 != 0 {
            continue;
        }
        let js = m & SM_M_PACKAGE_JSON != 0;
        let cmd = match c.name.as_str() {
            "node_modules" if js => {
                if m & SM_M_PNPM != 0 {
                    "pnpm install"
                } else if m & SM_M_YARN != 0 {
                    "yarn install"
                } else if m & SM_M_BUN != 0 {
                    "bun install"
                } else {
                    "npm install"
                }
            }
            ".next" if js => "npm run build",
            "target" if m & SM_M_CARGO != 0 => "cargo build",
            "bin" | "obj" if m & (SM_M_CSPROJ | SM_M_SLN) != 0 => "dotnet build",
            ".venv" | "venv"
                if m & (SM_M_REQUIREMENTS | SM_M_PYPROJECT) != 0
                    && local(&Path::new(&t.path(j)).join(r"Scripts\python.exe")) =>
            {
                if m & SM_M_PYPROJECT != 0 {
                    "uv sync"
                } else {
                    r"python -m venv .venv && .venv\Scripts\pip install -r requirements.txt"
                }
            }
            "dist" | "build" | "out" if crate::reclaim::guards::ignored(&path, &c.name) => {
                if js {
                    "npm run build"
                } else if m & SM_M_CMAKE != 0 {
                    "cmake -S . -B build && cmake --build build"
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        let mut i = item(&c.name, &t.path(j), c.bytes, Tier::Regenerable, cmd);
        i.preselected = sleeping && m & SM_M_GIT != 0;
        i.reason = "Build output / 构建产物".into();
        i.warnings.push("直接删除 · Permanent deletion".into());
        crate::scanner::shared::SharedAccounting::from_tree(t, j, &mut i);
        items.push(i)
    }
    let mut x = thing(
        ThingKind::Project,
        Path::new(&path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
        &path,
        n.bytes,
        items,
    );
    x.activity_source = source;
    x.last_active = last;
    if sleeping {
        x.detail = "sleeping".into()
    }
    out.push(x)
}
