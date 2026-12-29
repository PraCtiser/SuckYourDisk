use super::*;
use crate::{scanner::walker::CancelToken, volume::wide};
use anyhow::{ensure, Result};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, System::Diagnostics::ToolHelp::*};
use windows_sys::Win32::{
    System::{JobObjects::*, Threading::*},
    UI::Shell::*,
};
use winreg::{enums::*, RegKey};
const CACHE: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "Temp",
    "Crashpad",
];
pub fn processes() -> Result<HashSet<String>> {
    let mut names = HashSet::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        ensure!(snap != INVALID_HANDLE_VALUE, "Process snapshot unavailable");
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of_val(&e) as _;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            names.insert(
                String::from_utf16_lossy(&e.szExeFile)
                    .trim_end_matches('\0')
                    .to_lowercase(),
            );
            ok = Process32NextW(snap, &mut e)
        }
        let end = GetLastError();
        CloseHandle(snap);
        ensure!(
            end == ERROR_NO_MORE_FILES && !names.is_empty(),
            "Process enumeration incomplete"
        )
    }
    Ok(names)
}
#[derive(Default)]
struct App {
    key: String,
    name: String,
    publisher: String,
    install: PathBuf,
    cmd: String,
    package: String,
    admin: bool,
    estimate: u64,
    icon: String,
}
fn valid_install(p: &Path) -> bool {
    if !p.is_absolute()
        || p.parent().is_none()
        || p.to_string_lossy().as_bytes().get(1) != Some(&b':')
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let lower = p.to_string_lossy().replace('/', "\\").to_lowercase();
    let dir = Path::new(&lower);
    if [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok())
    .any(|v| dir == Path::new(&v.to_lowercase()))
        || ["SystemRoot", "TEMP", "TMP"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .any(|v| dir.starts_with(v.to_lowercase()))
        || dir.ancestors().filter_map(Path::file_name).any(|v| {
            matches!(
                v.to_str(),
                Some(
                    "temp"
                        | "tmp"
                        | "package cache"
                        | "system32"
                        | "syswow64"
                        | "windows"
                        | "common files"
                )
            )
        })
        || matches!(
            dir.file_name().and_then(|n| n.to_str()),
            Some(
                "program files"
                    | "program files (x86)"
                    | "programdata"
                    | "users"
                    | "programs"
                    | "windowsapps"
                    | "appdata"
            )
        )
    {
        return false;
    }
    local(p) && p.is_dir()
}
fn is_msi(exe: &str) -> bool {
    exe.eq_ignore_ascii_case("msiexec")
        || exe.eq_ignore_ascii_case("msiexec.exe")
        || std::env::var("SystemRoot").is_ok_and(|root| {
            ["System32", "SysWOW64"].iter().any(|d| {
                exe.eq_ignore_ascii_case(
                    &Path::new(&root)
                        .join(d)
                        .join("msiexec.exe")
                        .to_string_lossy(),
                )
            })
        })
}
pub fn split_command(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.contains('\0') {
        return None;
    }
    let (exe, args) = if let Some(q) = raw.strip_prefix('"') {
        q.split_once('"')?
    } else {
        let first = raw.split_whitespace().next()?;
        if is_msi(first) {
            (first, &raw[first.len()..])
        } else {
            let end = raw
                .to_ascii_lowercase()
                .match_indices(".exe")
                .map(|(i, _)| i + 4)
                .find(|&i| raw[i..].is_empty() || raw[i..].starts_with(char::is_whitespace))?;
            let (exe, args) = raw.split_at(end);
            if !is_msi(exe) && (!Path::new(exe).is_absolute() || !Path::new(exe).is_file()) {
                return None;
            }
            (exe, args)
        }
    };
    if exe.is_empty() || Path::new(exe).file_name()?.eq_ignore_ascii_case("cmd.exe") {
        return None;
    }
    Some((exe.into(), args.trim().into()))
}
fn sources() -> [(winreg::HKEY, &'static str); 4] {
    [
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        ),
    ]
}
fn registered(key: &str) -> Result<bool> {
    let (index, name) = key
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("Invalid app key"))?;
    let (hive, path) = sources()[index.parse::<usize>()?];
    match RegKey::predef(hive).open_subkey_with_flags(format!(r"{path}\{name}"), KEY_QUERY_VALUE) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn registry() -> Vec<App> {
    let mut apps = vec![];
    for (index, (hive, path)) in sources().into_iter().enumerate() {
        let Ok(root) = RegKey::predef(hive).open_subkey(path) else {
            continue;
        };
        for key in root.enum_keys().flatten() {
            let Ok(k) = root.open_subkey(&key) else {
                continue;
            };
            let get = |name: &str| k.get_value::<String, _>(name).unwrap_or_default();
            let mut a = App {
                key: format!("{index}:{key}"),
                admin: index < 2,
                name: get("DisplayName"),
                publisher: get("Publisher"),
                install: get("InstallLocation").trim_matches('"').into(),
                cmd: get("QuietUninstallString"),
                icon: get("DisplayIcon")
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim_matches('"')
                    .into(),
                estimate: k.get_value::<u32, _>("EstimatedSize").unwrap_or_default() as u64 * 1024,
                ..Default::default()
            };
            if a.cmd.is_empty() {
                a.cmd = get("UninstallString")
            }
            if index == 3 {
                a.package = key.clone();
                a.name = key.split('_').next().unwrap_or("").into();
                a.install = get("PackageRootFolder").into();
                if !a.install.is_absolute() {
                    a.install = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default())
                        .join("WindowsApps")
                        .join(key)
                }
            }
            if !valid_install(&a.install) {
                a.install = Path::new(&a.icon)
                    .parent()
                    .filter(|p| valid_install(p))
                    .map(Path::to_owned)
                    .or_else(|| {
                        split_command(&a.cmd).and_then(|(exe, _)| {
                            Path::new(&exe)
                                .parent()
                                .filter(|p| valid_install(p))
                                .map(Path::to_owned)
                        })
                    })
                    .unwrap_or_default();
            }
            if !a.name.is_empty() && k.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 0 {
                apps.push(a)
            }
        }
    }
    apps
}
impl App {
    fn approval(&self) -> String {
        use sha2::{Digest, Sha256};
        let raw = serde_json::json!([
            self.key,
            self.name,
            self.publisher,
            self.install,
            self.cmd,
            self.package
        ])
        .to_string();
        Sha256::digest(raw)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn running(&self, names: &HashSet<String>) -> bool {
        let matches = |path: &Path| {
            path.file_name().is_some_and(|s| {
                let name = s.to_string_lossy().to_lowercase();
                name.ends_with(".exe") && names.contains(&name)
            })
        };
        let exe = split_command(&self.cmd);
        matches(Path::new(&self.icon))
            || exe.is_some_and(|(s, _)| matches(Path::new(&s)))
            || self.install.is_absolute()
                && local(&self.install)
                && std::fs::read_dir(&self.install)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| matches(&e.path()) && e.file_type().is_ok_and(|t| t.is_file()))
    }
    fn data(&self) -> Vec<PathBuf> {
        // Only explicitly attributed application-owned directories can be recycled.
        let rel = match (self.name.as_str(), self.publisher.as_str()) {
            ("Notion", "Notion Labs, Inc." | "Notion Labs, Inc") => "Notion",
            ("Discord", "Discord Inc.") => "discord",
            ("Slack", "Slack Technologies Inc." | "Slack Technologies LLC") => "Slack",
            ("Figma", "Figma, Inc.") => "Figma",
            ("Obsidian", "Dynalist Inc.") => "obsidian",
            ("Spotify", "Spotify AB") => "Spotify",
            (
                "Visual Studio Code" | "Microsoft Visual Studio Code (User)",
                "Microsoft Corporation",
            ) => "Code",
            _ => return vec![],
        };
        ["LOCALAPPDATA", "APPDATA", "PROGRAMDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join(rel))
            .filter(|p| {
                local(p)
                    && p.is_dir()
                    && !self.install.starts_with(p)
                    && (!self.install.is_absolute() || !p.starts_with(&self.install))
            })
            .collect()
    }
    fn caches(&self) -> Vec<PathBuf> {
        self.data()
            .into_iter()
            .flat_map(|p| CACHE.iter().map(move |c| p.join(c)))
            .filter(|p| {
                p.is_dir()
                    && local(p)
                    && crate::reclaim::guards::Guards::check(&p.to_string_lossy()).is_ok()
            })
            .collect()
    }
    fn command(&self) -> Result<Launch> {
        let system = PathBuf::from(std::env::var("SystemRoot")?).join("System32");
        if !self.package.is_empty() {
            ensure!(self
                .package
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)));
            return Ok(Launch {
                exe: system.join(r"WindowsPowerShell\v1.0\powershell.exe"),
                args: format!(
                    r#"-NoProfile -NonInteractive -Command "Remove-AppxPackage -Package '{}' -ErrorAction Stop""#,
                    self.package
                ),
            });
        }
        let (exe, args) =
            split_command(&self.cmd).ok_or_else(|| anyhow::anyhow!("Malformed command"))?;
        if is_msi(&exe) {
            let start = args
                .find('{')
                .ok_or_else(|| anyhow::anyhow!("MSI product code missing"))?;
            let guid = args.get(start..start + 38).unwrap_or("");
            ensure!(
                guid.ends_with('}')
                    && guid[1..37]
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() || c == '-')
            );
            return Ok(Launch {
                exe: system.join("msiexec.exe"),
                args: format!("/x {guid}"),
            });
        }
        let p = Path::new(&exe);
        let lower = exe.to_lowercase();
        ensure!(
            !lower.starts_with(&std::env::var("SystemRoot")?.to_lowercase())
                && lower.as_bytes().get(1) == Some(&b':')
                && !lower.split(['/', '\\']).any(|c| c == ".."),
            "Invalid uninstaller"
        );
        ensure!(
            p.is_absolute()
                && p.is_file()
                && local(p)
                && exe.to_lowercase().ends_with(".exe")
                && !p.starts_with(system),
            "Unsupported uninstaller"
        );
        Ok(Launch {
            exe: p.into(),
            args,
        })
    }
    fn build(&self, t: &ScanTree, running: bool) -> Option<Thing> {
        let node = |p: &Path| t.find(&p.to_string_lossy());
        let root = node(&self.install);
        let data: Vec<_> = self
            .data()
            .into_iter()
            .filter(|p| node(p).is_some())
            .collect();
        let fallback = PathBuf::from(std::env::var_os("SystemRoot")?);
        if root.is_none()
            && data.is_empty()
            && (node(&fallback).is_none()
                || self.install.is_absolute()
                    && !self
                        .install
                        .to_string_lossy()
                        .to_lowercase()
                        .starts_with(&t.path(0).to_lowercase()))
        {
            return None;
        }
        let scope = PathBuf::from(t.path(0));
        let p = if root.is_some() {
            &self.install
        } else {
            data.first().unwrap_or(if self.install.is_absolute() {
                &self.install
            } else {
                &scope
            })
        };
        let size = |p: &PathBuf| node(p).map(|n| t.size(n)).unwrap_or(0);
        let owner = if self.install.is_absolute() {
            self.install
                .to_string_lossy()
                .to_lowercase()
                .starts_with(&scope.to_string_lossy().to_lowercase())
        } else {
            node(&fallback).is_some()
        };
        let bytes = root
            .map(|n| t.size(n))
            .filter(|b| *b > 0)
            .unwrap_or(if owner { self.estimate } else { 0 })
            + data.iter().map(size).sum::<u64>();
        let mut items = vec![];
        let mut ids = vec![];
        for (uninstall, paths) in [
            (
                false,
                self.caches()
                    .into_iter()
                    .filter(|p| node(p).is_some())
                    .collect::<Vec<_>>(),
            ),
            (
                true,
                data.iter()
                    .filter(|p| crate::reclaim::guards::Guards::check(&p.to_string_lossy()).is_ok())
                    .cloned()
                    .collect(),
            ),
        ] {
            if uninstall && !owner {
                continue;
            }
            let enabled = if uninstall {
                !self.package.is_empty() || !self.cmd.is_empty()
            } else {
                !paths.is_empty()
            };
            let mut i = item(
                if uninstall { "uninstall" } else { "cache" },
                &p.to_string_lossy(),
                if uninstall {
                    bytes
                } else {
                    paths.iter().map(size).sum()
                },
                if !enabled {
                    Tier::Guide
                } else if uninstall {
                    Tier::Yours
                } else {
                    Tier::Regenerable
                },
                "",
            );
            i.app = i.label.clone();
            i.id = format!("app:{}:{}", self.key, i.app);
            if !owner {
                i.id.push_str(&t.path(0));
            }
            if uninstall {
                i.label = format!("{} · uninstall", self.name);
                i.covers = ids.clone();
                if paths.len() < data.len() {
                    i.warnings
                        .push("受保护的数据目录将保留 / Protected data will be kept".into())
                }
                for path in &paths {
                    i.warnings.push(format!(
                        "回收残留 / Recycle if left over · {}",
                        path.display()
                    ))
                }
                if self.admin {
                    i.warnings
                        .push("需要管理员确认 / Administrator approval required".into())
                }
            } else {
                ids.push(i.id.clone())
            }
            if enabled {
                i.action = Some(ReclaimAction::Application {
                    key: self.approval(),
                    uninstall,
                    paths: paths
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                })
            }
            if running {
                i.warnings
                    .push("运行中，已保护 / Running, protected".into())
            }
            items.push(i)
        }
        let mut x = thing(
            ThingKind::App,
            &self.name,
            &p.to_string_lossy(),
            bytes,
            items,
        );
        x.id = format!("app:{}", self.key);
        x.reclaimable = x.reclaimable.min(bytes);
        x.last_active = data
            .iter()
            .chain(self.install.is_absolute().then_some(p))
            .filter_map(|p| node(p))
            .map(|n| t.nodes[n].modified)
            .max()
            .unwrap_or_default();
        if running {
            x.detail = "running".into()
        } else if x.last_active > 0 && chrono::Utc::now().timestamp() - x.last_active > 90 * 86400 {
            x.detail = "idle >90d".into()
        }
        Some(x)
    }
}
pub(super) fn collect(t: &ScanTree, out: &mut Vec<Thing>) {
    let system = std::env::var("SystemRoot").unwrap_or_default();
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let mut list = if t.find(&system).is_some()
        || t.find(&home).is_some()
        || Path::new(&t.path(0)).parent().is_none()
    {
        registry()
    } else {
        vec![]
    };
    for base in ["PortableApps", "Tools"] {
        let root = Path::new(&t.nodes[0].name).join(base);
        if let Some(n) = t.find(&root.to_string_lossy()) {
            for &j in t.children(n) {
                let name = t.nodes[j].name.clone();
                let install = root.join(&name);
                if install.join(format!("{name}.exe")).is_file() {
                    list.push(App {
                        key: t.path(j),
                        install,
                        name,
                        ..Default::default()
                    })
                }
            }
        }
    }
    if list.is_empty() {
        return;
    }
    let names = processes().ok();
    for a in list {
        if let Some(x) = a.build(t, names.as_ref().is_none_or(|s| a.running(s))) {
            out.push(x)
        }
    }
}
fn approved(key: &str, uninstall: bool, paths: &[String]) -> Result<App> {
    let a = registry()
        .into_iter()
        .find(|a| a.approval() == key)
        .ok_or_else(|| anyhow::anyhow!("App changed"))?;
    ensure!(
        !a.running(&processes()?),
        "请关闭应用及后台进程 / Close the app and background processes"
    );
    let valid = if uninstall { a.data() } else { a.caches() };
    for p in paths {
        ensure!(valid.contains(&PathBuf::from(p)));
        crate::reclaim::guards::Guards::check(p)?
    }
    Ok(a)
}
pub(crate) fn measure_targets(key: &str, uninstall: bool, paths: &[String]) -> Result<Vec<String>> {
    let a = approved(key, uninstall, paths)?;
    let mut targets = vec![];
    if uninstall && valid_install(&a.install) {
        targets.push(a.install.to_string_lossy().into_owned())
    }
    targets.extend_from_slice(paths);
    Ok(targets)
}
pub(crate) fn run(key: &str, uninstall: bool, paths: &[String], c: &CancelToken) -> Result<()> {
    let a = approved(key, uninstall, paths)?;
    if uninstall {
        a.command()?.wait(a.admin, c)?;
        converge(c, || registered(&a.key))?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_executable_names() {
        let exe = std::env::current_exe().unwrap();
        let a = App {
            icon: r"C:\Tools\Editor.EXE".into(),
            cmd: r#""C:\Program Files\Remove.exe" /quiet other.exe"#.into(),
            install: exe.parent().unwrap().into(),
            ..Default::default()
        };
        for name in [
            "editor.exe",
            "remove.exe",
            &exe.file_name().unwrap().to_string_lossy().to_lowercase(),
        ] {
            assert!(a.running(&HashSet::from([name.to_owned()])));
        }
        assert!(!a.running(&HashSet::from(["other.exe".into(), "myeditor.exe".into()])));
    }
    #[test]
    fn commands_are_bound_to_scan() {
        let mut a = App {
            name: "Notion".into(),
            icon: "Notion.exe".into(),
            cmd: "cmd.exe /c bad".into(),
            ..Default::default()
        };
        assert!(a.command().is_err());
        assert!(a.data().is_empty());
        let first = a.approval();
        a.cmd = "MsiExec.exe /I{00000000-0000-0000-0000-000000000000}".into();
        assert_ne!(a.approval(), first);
        assert_eq!(
            a.command().unwrap().args.split_whitespace().next().unwrap(),
            "/x"
        );
        a.package = "bad;input".into();
        assert!(a.command().is_err());
        assert!(a.running(&HashSet::from(["notion.exe".to_string()])));
        assert!(processes().unwrap().contains(
            &std::env::current_exe()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_lowercase()
        ))
    }
}

struct Launch {
    exe: PathBuf,
    args: String,
}
fn success(code: u32) -> bool {
    matches!(code, 0 | 3010 | 1641)
}
fn check(c: &CancelToken) -> Result<()> {
    ensure!(
        !c.stopped(),
        "已停止等待，卸载程序可能仍在运行 / Stopped waiting for uninstaller"
    );
    Ok(())
}
fn converge(c: &CancelToken, mut present: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        check(c)?;
        if !present()? {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "卸载未完成或已在向导中取消 / Uninstall was cancelled or did not complete"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}
impl Launch {
    fn start(&self, admin: bool) -> Result<(OwnedHandle, Option<OwnedHandle>)> {
        let exe = wide(&self.exe.to_string_lossy());
        unsafe {
            if !admin {
                let mut si = STARTUPINFOW::default();
                si.cb = std::mem::size_of_val(&si) as _;
                let mut pi = PROCESS_INFORMATION::default();
                let mut line = wide(&format!(r#""{}" {}"#, self.exe.display(), self.args));
                if CreateProcessW(
                    exe.as_ptr(),
                    line.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    CREATE_SUSPENDED,
                    std::ptr::null(),
                    std::ptr::null(),
                    &si,
                    &mut pi,
                ) != 0
                {
                    let process = OwnedHandle::from_raw_handle(pi.hProcess);
                    let thread = OwnedHandle::from_raw_handle(pi.hThread);
                    // Nested jobs may be disallowed. In that case rely on registry convergence.
                    let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                    let job = (!h.is_null())
                        .then(|| OwnedHandle::from_raw_handle(h))
                        .filter(|j| AssignProcessToJobObject(j.as_raw_handle(), pi.hProcess) != 0);
                    if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                        let err = std::io::Error::last_os_error();
                        TerminateProcess(pi.hProcess, 1);
                        return Err(err.into());
                    }
                    return Ok((process, job));
                }
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(ERROR_ELEVATION_REQUIRED as i32) {
                    return Err(err.into());
                }
            }
            let args = wide(&self.args);
            let verb = wide("runas");
            let mut info = SHELLEXECUTEINFOW::default();
            info.cbSize = std::mem::size_of_val(&info) as _;
            info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
            info.lpVerb = verb.as_ptr();
            info.lpFile = exe.as_ptr();
            info.lpParameters = args.as_ptr();
            info.nShow = 1;
            if ShellExecuteExW(&mut info) == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            ensure!(!info.hProcess.is_null(), "Uninstaller handle unavailable");
            Ok((OwnedHandle::from_raw_handle(info.hProcess), None))
        }
    }
    fn wait(&self, admin: bool, c: &CancelToken) -> Result<()> {
        check(c)?;
        let (process, job) = self.start(admin)?;
        let h = process.as_raw_handle();
        loop {
            check(c)?;
            match unsafe { WaitForSingleObject(h, 250) } {
                WAIT_TIMEOUT => continue,
                WAIT_OBJECT_0 => break,
                _ => return Err(std::io::Error::last_os_error().into()),
            }
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(h, &mut code) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if let Some(job) = job {
            loop {
                check(c)?;
                let mut ids = JOBOBJECT_BASIC_PROCESS_ID_LIST::default();
                // A single slot suffices. ERROR_MORE_DATA also means children remain.
                let ok = unsafe {
                    QueryInformationJobObject(
                        job.as_raw_handle(),
                        JobObjectBasicProcessIdList,
                        (&mut ids as *mut JOBOBJECT_BASIC_PROCESS_ID_LIST).cast(),
                        std::mem::size_of_val(&ids) as _,
                        std::ptr::null_mut(),
                    )
                };
                if ok != 0 {
                    if ids.NumberOfAssignedProcesses == 0 {
                        break;
                    }
                } else {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                        return Err(err.into());
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        ensure!(success(code), "卸载失败 / Uninstall failed ({code})");
        Ok(())
    }
}

#[cfg(test)]
mod uninstall_tests {
    use super::*;
    #[test]
    fn codes_and_msi() {
        for code in [0, 3010, 1641] {
            assert!(success(code))
        }
        for code in [1, 1602, 1603] {
            assert!(!success(code))
        }
        let root = std::env::var("SystemRoot").unwrap();
        for exe in [
            "msiexec".into(),
            "MsiExec.exe".into(),
            format!(r"{root}\System32\msiexec.exe"),
            format!(r"{root}\SysWOW64\msiexec.exe"),
        ] {
            for switch in ["/I", "/X"] {
                let guid = "{00000000-0000-0000-0000-000000000000}";
                let app = App {
                    cmd: format!("{exe} {switch}{guid}"),
                    ..Default::default()
                };
                assert_eq!(app.command().unwrap().args, format!("/x {guid}"));
            }
        }
        assert!(split_command("cmd.exe /c bad").is_none());
        assert!(!valid_install(Path::new(&root)));
    }
    #[test]
    fn convergence_and_stop() {
        let c = CancelToken::default();
        let mut count = 0;
        converge(&c, || {
            count += 1;
            Ok(count < 3)
        })
        .unwrap();
        assert_eq!(count, 3);
        assert!(converge(&c, || {
            c.stop();
            Ok(true)
        })
        .is_err());
    }
    #[test]
    fn stub_waits_for_child_and_measures_deletion() {
        use crate::reclaim::executor::target_bytes;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-output")
            .join(format!(
                "stub-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_micros()
            ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("payload"), vec![42u8; 123456]).unwrap();
        let paths = [dir.to_string_lossy().into_owned()];
        let c = CancelToken::default();
        let before = target_bytes(&paths, &c).unwrap();
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let stub = Launch {
            exe: system.join("cmd.exe"),
            args: format!(
                r#"/d /c start "" /b "{}" -NoProfile -NonInteractive -Command "Start-Sleep -Milliseconds 800; Remove-Item -LiteralPath '{}' -Recurse -Force""#,
                system
                    .join(r"WindowsPowerShell\v1.0\powershell.exe")
                    .display(),
                paths[0].replace('\'', "''")
            ),
        };
        let start = Instant::now();
        stub.wait(false, &c).unwrap();
        assert!(!dir.exists());
        assert!(start.elapsed() >= Duration::from_millis(800));
        converge(&c, || Ok(dir.try_exists()?)).unwrap();
        assert_eq!(before - target_bytes(&paths, &c).unwrap(), 123456);
    }
}
