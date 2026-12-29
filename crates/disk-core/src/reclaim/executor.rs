use super::{blocking, guards::*};
use crate::recognizers::{apps, browsers, media_frames};
use crate::{models::*, scanner::walker::*, store::*, volume};
use anyhow::{ensure, Result};
use std::{fs, os::windows::process::CommandExt, path::Path, time::Duration};
use windows::{
    core::PCWSTR,
    Win32::{System::Com::*, UI::Shell::*},
};
fn recycle(p: &str) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let r = (|| -> Result<()> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_SILENT
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI,
            )?;
            let w = volume::wide(p);
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            ensure!(
                !op.GetAnyOperationsAborted()?.as_bool() && !Path::new(p).try_exists()?,
                "Recycle failed"
            );
            Ok(())
        })();
        CoUninitialize();
        r
    }
}
fn check_stop(c: &CancelToken) -> Result<()> {
    ensure!(!c.stopped(), "Stopped");
    Ok(())
}
fn remove(p: &str, c: &CancelToken, trash: bool) -> Result<()> {
    validated_remove(p, c, trash, false)
}
fn validated_remove(p: &str, c: &CancelToken, trash: bool, special: bool) -> Result<()> {
    Guards::check(p)?;
    let path = long(p);
    let name = path.file_name().unwrap().to_string_lossy();
    if !trash && !special {
        ensure!(
            matches!(
                name.as_ref(),
                "node_modules"
                    | ".next"
                    | ".venv"
                    | "venv"
                    | "target"
                    | "bin"
                    | "obj"
                    | "dist"
                    | "build"
                    | "out"
            ) && path.is_dir()
                && untracked(p),
            "Git verification failed"
        );
        if matches!(name.as_ref(), "dist" | "build" | "out") {
            ensure!(
                ignored(&Path::new(p).parent().unwrap().to_string_lossy(), &name),
                "Not ignored"
            )
        }
    }
    let mut batch = vec![];
    for e in walkdir::WalkDir::new(&path).follow_root_links(false) {
        check_stop(c)?;
        let e = e?;
        let s = e
            .path()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid name"))?
            .trim_start_matches(r"\\?\");
        Guards::check(s)?;
        if e.file_type().is_file() {
            batch.push(s.to_string())
        }
        if batch.len() >= 512 {
            locks(&batch)?;
            batch.clear()
        }
    }
    if !batch.is_empty() {
        locks(&batch)?
    }
    check_stop(c)?;
    if trash {
        return recycle(p);
    }
    if !special && matches!(name.as_ref(), "venv" | ".venv") {
        let cfg = fs::read_to_string(path.join("pyvenv.cfg"))?;
        let mut packages = vec![];
        for e in fs::read_dir(path.join(r"Lib\site-packages"))? {
            let n = e?.file_name().to_string_lossy().into_owned();
            if n.ends_with(".dist-info") || n.ends_with(".egg-info") {
                packages.push(n)
            }
        }
        ReportStore::open()?.journal(
            p,
            &serde_json::json!({"cfg":cfg,"packages":packages}).to_string(),
        )?
    }
    ensure!(special || untracked(p), "Git changed");
    for e in walkdir::WalkDir::new(path)
        .follow_root_links(false)
        .contents_first(true)
    {
        check_stop(c)?;
        let e = e?;
        let p = e.path();
        ensure!(local(p), "Unsafe entry");
        let mut perm = fs::symlink_metadata(p)?.permissions();
        if perm.readonly() {
            perm.set_readonly(false);
            fs::set_permissions(p, perm)?
        }
        if e.file_type().is_dir() {
            fs::remove_dir(p)?
        } else {
            fs::remove_file(p)?
        }
    }
    Ok(())
}
fn locks(b: &[String]) -> Result<()> {
    let h = blocking::holders(b)?;
    ensure!(h.is_empty(), "Locked (PID, creation time) {h:?}");
    Ok(())
}
fn action(a: &ReclaimAction, c: &CancelToken) -> Result<()> {
    check_stop(c)?;
    use ReclaimAction::*;
    match a {
        Browser {
            browser,
            path,
            table,
        } => {
            browsers::check(browser, Path::new(path), table)?;
            if table.is_empty() {
                validated_remove(path, c, false, true)?
            } else {
                browsers::erase(Path::new(path), table)?
            }
        }
        Application {
            key,
            uninstall,
            paths,
        } => {
            apps::run(key, *uninstall, paths, c)?;
            for p in paths {
                if Path::new(p).try_exists()? {
                    validated_remove(p, c, *uninstall, true)?
                }
            }
        }
        Frames { paths, matched } => {
            media_frames::verify(paths, *matched)?;
            for p in paths {
                Guards::check(p)?
            }
            for batch in paths.chunks(512) {
                check_stop(c)?;
                locks(batch)?
            }
            for p in paths {
                check_stop(c)?;
                Guards::check(p)?;
                if *matched {
                    fs::remove_file(p)?
                } else {
                    recycle(p)?
                }
            }
        }
        Delete { path } => remove(path, c, false)?,
        Trash { path } => remove(path, c, true)?,
        DeleteAll { paths } | TrashAll { paths } => {
            for p in paths {
                remove(p, c, matches!(a, TrashAll { .. }))?
            }
        }
        Compound { actions } => {
            for a in actions {
                action(a, c)?
            }
        }
        Command {
            program,
            args,
            target_paths,
            ..
        } => {
            let cmd = format!("{} {}", program, args.join(" "));
            ensure!(
                args.iter().all(|s| !s.contains(' '))
                    && matches!(
                        cmd.as_str(),
                        "uv cache prune"
                            | "pnpm store prune"
                            | "npm cache verify"
                            | "bun pm cache rm"
                            | "yarn cache clean"
                            | "pip cache purge"
                            | "dotnet nuget locals global-packages --clear"
                            | "scoop cache rm *"
                    ),
                "Unsupported tool"
            );
            for p in target_paths {
                Guards::check(p)?
            }
            let exe = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .filter(|p| p.is_absolute())
                .map(|p| p.join(format!("{program}.exe")))
                .find(|p| p.is_file() && local(p))
                .ok_or_else(|| anyhow::anyhow!("{program}.exe unavailable"))?;
            let mut child = std::process::Command::new(exe)
                .creation_flags(0x08000000)
                .current_dir(crate::activity::home())
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            loop {
                if let Some(s) = child.try_wait()? {
                    ensure!(s.success(), "Tool failed {s}");
                    break;
                }
                if c.stopped() {
                    let _ = child.kill();
                    let _ = child.wait();
                    check_stop(c)?
                }
                std::thread::sleep(Duration::from_millis(120))
            }
        }
    }
    Ok(())
}
pub fn execute(
    plan: CleanPlan,
    c: &CancelToken,
    demo: bool,
    notify: impl Fn(&CleanRunSnapshot),
) -> CleanRunSnapshot {
    let mut run = CleanRunSnapshot {
        rows: plan
            .items
            .into_iter()
            .map(|item| CleanRow {
                item,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    for j in 0..run.rows.len() {
        if c.stopped() {
            break;
        }
        run.rows[j].state = CleanRowState::Running;
        notify(&run);
        let row = &mut run.rows[j];
        let i = &row.item;
        let result = if demo {
            std::thread::sleep(Duration::from_millis(650));
            Ok(i.estimate)
        } else {
            only_real(i, c)
        };
        match result {
            Ok(b) => {
                row.freed = b;
                run.freed += b;
                row.state = CleanRowState::Done
            }
            Err(e) => {
                row.error = e.to_string();
                row.state = CleanRowState::Failed
            }
        }
        notify(&run)
    }
    run.state = if c.stopped() {
        CleanRunState::Stopped
    } else {
        CleanRunState::Finished
    };
    notify(&run);
    run
}
fn only_real(i: &ReclaimItem, c: &CancelToken) -> Result<u64> {
    if let Some(
        a @ ReclaimAction::Application {
            key,
            uninstall: true,
            paths,
        },
    ) = &i.action
    {
        let targets = apps::measure_targets(key, true, paths)?;
        let mount = targets.first().unwrap_or(&i.path);
        let bytes = target_bytes(&targets, c)?;
        let before = volume::current(mount).ok();
        action(a, c)?;
        let remaining = target_bytes(&targets, c)?;
        let volume_delta = before
            .zip(volume::current(mount).ok())
            .filter(|(b, a)| b.id == a.id)
            .map_or(0, |(b, a)| a.free.saturating_sub(b.free));
        return Ok(bytes.saturating_sub(remaining).max(volume_delta));
    }
    let before = volume::current(&i.path)?;
    action(
        i.action
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Read only"))?,
        c,
    )?;
    let after = volume::current(&i.path)?;
    ensure!(before.id == after.id);
    Ok(after.free.saturating_sub(before.free))
}
pub(crate) fn target_bytes(paths: &[String], c: &CancelToken) -> Result<u64> {
    use std::os::windows::fs::MetadataExt;
    let mut sum = 0u64;
    for path in paths {
        check_stop(c)?;
        if !local(Path::new(path)) {
            continue;
        }
        for entry in walkdir::WalkDir::new(path)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                !c.stopped()
                    && e.metadata()
                        .is_ok_and(|m| m.file_attributes() & (CLOUD | 1024) == 0)
            })
        {
            check_stop(c)?;
            if let Ok(e) = entry {
                if e.file_type().is_file() {
                    if let Ok(m) = e.metadata() {
                        sum = sum.saturating_add(m.len())
                    }
                }
            }
        }
    }
    check_stop(c)?;
    Ok(sum)
}
