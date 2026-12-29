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
    serve_named(PIPE, STOP.get_or_init(Default::default))
}
fn serve_named(name: &str, c: &CancelToken) -> Result<()> {
    unsafe {
        let mut sd = null_mut();
        // Only the owner (also supports unprivileged foreground mode), SYSTEM and
        // administrators can create instances. Interactive clients get data access only.
        let acl = wide(
            "D:P(D;;GA;;;NU)(D;;GA;;;AN)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x12019b;;;IU)",
        );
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
        let mut listeners = Vec::new();
        for n in 0..4 {
            let h = CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX
                    | if n == 0 {
                        FILE_FLAG_FIRST_PIPE_INSTANCE
                    } else {
                        0
                    },
                PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
                4,
                65536,
                4096,
                0,
                &sa,
            );

            if h == INVALID_HANDLE_VALUE {
                let e = io::Error::last_os_error();
                LocalFree(sd);
                return Err(e.into());
            }
            listeners.push(File::from_raw_handle(h));
        }
        LocalFree(sd);
        std::thread::scope(|scope| {
            let workers: Vec<_> = listeners
                .into_iter()
                .map(|f| {
                    scope.spawn(move || {
                        let result = listen(f, c);
                        c.stop();
                        result
                    })
                })
                .collect();
            for w in workers {
                w.join().unwrap()?;
            }
            Ok(())
        })
    }
}
fn listen(f: File, c: &CancelToken) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    unsafe {
        let h = f.as_raw_handle();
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

#[test]
fn concurrent_clients_use_isolated_pipe() {
    let name = format!(r"\\.\pipe\smd-test-{}", std::process::id());
    let stop = CancelToken::default();
    std::thread::scope(|s| {
        let server = s.spawn(|| serve_named(&name, &stop));
        let ready = (0..40).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            matches!(
                HelperClient::connect(&name, Request::Ping),
                Ok(Response::Pong)
            )
        });
        let clients: Vec<_> = (0..8)
            .map(|_| s.spawn(|| HelperClient::connect(&name, Request::Ping)))
            .collect();
        let replies: Vec<_> = clients.into_iter().map(|c| c.join()).collect();
        stop.stop();
        server.join().unwrap().unwrap();
        assert!(ready);
        for reply in replies {
            assert!(matches!(reply.unwrap().unwrap(), Response::Pong))
        }
    });
}
