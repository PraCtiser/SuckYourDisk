use anyhow::{ensure, Result};
use disk_core::{helper_proto::*, scanner::walker::CancelToken, volume::wide};
use std::{
    fs::File, io, os::windows::io::FromRawHandle, process::Command, ptr::null_mut, sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Services::*},
};
static STOP: OnceLock<CancelToken> = OnceLock::new();
const NAME: &str = "smd-helper";
fn serve() -> Result<()> {
    unsafe {
        let c = STOP.get_or_init(Default::default);
        let mut sd = null_mut();
        // Interactive clients have read/write data only, never FILE_CREATE_PIPE_INSTANCE.
        let acl = wide("D:P(D;;GA;;;NU)(D;;GA;;;AN)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)");
        ensure!(
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut()
            ) != 0
        );
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let h = CreateNamedPipeW(
            wide(PIPE).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
            1,
            65536,
            4096,
            0,
            &sa,
        );
        LocalFree(sd);
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        let f = File::from_raw_handle(h);
        while !c.stopped() {
            if ConnectNamedPipe(h, null_mut()) == 0 {
                match GetLastError() {
                    ERROR_PIPE_LISTENING => {
                        std::thread::sleep(std::time::Duration::from_millis(80));
                        continue;
                    }
                    ERROR_PIPE_CONNECTED => (),
                    _ => {
                        DisconnectNamedPipe(h);
                        continue;
                    }
                }
            }
            let mode = PIPE_WAIT;
            SetNamedPipeHandleState(h, &mode, null_mut(), null_mut());
            let (tx, rx) = std::sync::mpsc::channel();
            let mut pipe = f.try_clone()?;
            let token = c.clone();
            let worker = std::thread::spawn(move || {
                if let Ok(req) = receive(&mut pipe, 4096) {
                    let response = dispatch(req, &token)
                        .unwrap_or_else(|_| Response::Error("Unavailable".into()));
                    if send(&mut pipe, &response).is_ok() {
                        use std::os::windows::io::AsRawHandle;
                        FlushFileBuffers(pipe.as_raw_handle());
                    }
                }
                let _ = tx.send(());
            });
            let start = std::time::Instant::now();
            while !worker.is_finished() && !c.stopped() && start.elapsed().as_secs() < 60 {
                if rx
                    .recv_timeout(std::time::Duration::from_millis(200))
                    .is_ok()
                {
                    break;
                }
            }
            if !worker.is_finished() {
                use std::os::windows::io::AsRawHandle;
                windows_sys::Win32::System::IO::CancelSynchronousIo(worker.as_raw_handle());
            }
            DisconnectNamedPipe(h);
            let _ = worker.join();
            let mode = PIPE_NOWAIT;
            SetNamedPipeHandleState(h, &mode, null_mut(), null_mut());
        }
        drop(f);
        Ok(())
    }
}
unsafe extern "system" fn handler(
    code: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    if code == SERVICE_CONTROL_STOP {
        STOP.get_or_init(Default::default).stop()
    }
    0
}
unsafe extern "system" fn service(_: u32, _: *mut *mut u16) {
    let h = RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(handler), null_mut());
    if h.is_null() {
        return;
    }
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_RUNNING,
        dwControlsAccepted: SERVICE_ACCEPT_STOP,
        ..Default::default()
    };
    SetServiceStatus(h, &status);
    if serve().is_err() {
        status.dwWin32ExitCode = ERROR_GEN_FAILURE
    }
    status.dwCurrentState = SERVICE_STOPPED;
    status.dwControlsAccepted = 0;
    SetServiceStatus(h, &status);
}
fn sc(args: &[&str]) -> Result<()> {
    ensure!(
        Command::new(
            std::path::PathBuf::from(std::env::var("SystemRoot")?).join("System32/sc.exe")
        )
        .args(args)
        .status()?
        .success(),
        "SCM command failed"
    );
    Ok(())
}
fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("status") => println!("{}", HelperClient::status()),
        Some("--foreground") => serve()?,
        Some("install") => {
            let exe = std::env::current_exe()?;
            sc(&[
                "create",
                NAME,
                "binPath=",
                &format!("\"{}\"", exe.display()),
                "start=",
                "auto",
            ])?;
            sc(&["start", NAME])?
        }
        Some("uninstall") => {
            let _ = sc(&["stop", NAME]);
            sc(&["delete", NAME])?
        }
        None => unsafe {
            let mut name = wide(NAME);
            let table = [
                SERVICE_TABLE_ENTRYW {
                    lpServiceName: name.as_mut_ptr(),
                    lpServiceProc: Some(service),
                },
                SERVICE_TABLE_ENTRYW::default(),
            ];
            ensure!(
                StartServiceCtrlDispatcherW(table.as_ptr()) != 0,
                "Use --foreground to debug"
            )
        },
        _ => anyhow::bail!("status | install | uninstall | --foreground"),
    };
    Ok(())
}
