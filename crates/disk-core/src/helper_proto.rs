use crate::{
    live::usn::*,
    scanner::{mft, walker::CancelToken},
    volume,
};
use anyhow::{ensure, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    os::windows::io::FromRawHandle,
    time::Duration,
};
pub const PIPE: &str = r"\\.\pipe\SuckYourDiskHelper";
#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "method", content = "params", deny_unknown_fields)]
pub enum Request {
    Ping,
    Status,
    ScanMft {
        mount_point: String,
        volume_id: String,
    },
    QueryUsn {
        mount_point: String,
    },
    ReadUsn {
        mount_point: String,
        journal_id: u64,
        start_usn: i64,
    },
    PrivilegedAction,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Pong,
    Status { version: String },
    Mft(mft::Index),
    Journal(Journal),
    Changes(Changes),
    Error(String),
}
pub fn send(w: &mut impl Write, v: &impl Serialize) -> Result<()> {
    let b = serde_json::to_vec(v)?;
    ensure!(b.len() <= 128 << 20);
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(&b)?;
    Ok(())
}
pub fn receive<T: DeserializeOwned>(r: &mut impl Read, max: usize) -> Result<T> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    let n = u32::from_le_bytes(b) as usize;
    ensure!(n > 0 && n <= max);
    let mut data = vec![0; n];
    r.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}
pub fn dispatch(req: Request, c: &CancelToken) -> Result<Response> {
    use Request::*;
    Ok(match req {
        Ping => Response::Pong,
        Status => Response::Status {
            version: env!("CARGO_PKG_VERSION").into(),
        },
        PrivilegedAction => anyhow::bail!("Disabled"),
        ScanMft {
            mount_point,
            volume_id,
        } => {
            let v = Volume::open(&mount_point)?;
            ensure!(volume::current(&mount_point)?.id == volume_id);
            Response::Mft(mft::enumerate(v, c)?)
        }
        QueryUsn { mount_point } => Response::Journal(Volume::open(&mount_point)?.query()?),
        ReadUsn {
            mount_point,
            journal_id,
            start_usn,
        } => Response::Changes(Volume::open(&mount_point)?.read(
            Cursor {
                usn_journal_id: journal_id,
                next_usn: start_usn,
            },
            false,
        )?),
    })
}
pub struct HelperClient;
impl HelperClient {
    pub fn call(req: Request) -> Result<Response> {
        Self::connect(PIPE, req)
    }
    pub fn connect(name: &str, req: Request) -> Result<Response> {
        Self::cancellable(name, req, &CancelToken::default())
    }
    pub fn cancellable(name: &str, req: Request, c: &CancelToken) -> Result<Response> {
        use windows_sys::Win32::Storage::FileSystem::*;
        let max = match req {
            Request::ScanMft { .. } => 128 << 20,
            Request::ReadUsn { .. } => 32 << 20,
            _ => 4096,
        };
        let timeout = match req {
            Request::ScanMft { .. } => 60,
            Request::ReadUsn { .. } => 10,
            _ => 2,
        };
        let name = name.to_owned();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = tx.send((|| {
                let mut f = unsafe {
                    let mut retries = 8;
                    loop {
                        let h = CreateFileW(
                            volume::wide(&name).as_ptr(),
                            FILE_READ_DATA | FILE_WRITE_DATA,
                            0,
                            std::ptr::null(),
                            OPEN_EXISTING,
                            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                            std::ptr::null_mut(),
                        );
                        if h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                            let e = std::io::Error::last_os_error();
                            if e.raw_os_error()
                                == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32)
                                && retries > 0
                            {
                                retries -= 1;
                                std::thread::sleep(std::time::Duration::from_millis(60));
                                continue;
                            }
                            return Err(e.into());
                        }
                        break File::from_raw_handle(h);
                    }
                };
                send(&mut f, &req)?;
                receive(&mut f, max)
            })());
        });
        use std::os::windows::io::AsRawHandle;
        let start = std::time::Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => return v,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if !c.stopped() && start.elapsed() < Duration::from_secs(timeout) =>
                {
                    continue
                }
                Err(e) => {
                    unsafe {
                        windows_sys::Win32::System::IO::CancelSynchronousIo(worker.as_raw_handle());
                    }
                    return Err(e.into());
                }
            }
        }
    }
    pub fn status() -> serde_json::Value {
        match Self::call(Request::Status) {
            Ok(Response::Status { version }) => {
                serde_json::json!({"running":true,"version":version})
            }
            _ => serde_json::json!({"running":false}),
        }
    }
}
