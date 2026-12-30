use crate::{scanner::walker::*, volume::wide};
use crossbeam_channel::Sender;
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{Threading::*, IO::*},
    },
};
pub fn watch(root: &str, c: &CancelToken, tx: Sender<Option<String>>) -> windows::core::Result<()> {
    unsafe {
        use std::os::windows::io::AsRawHandle;
        let stop = HANDLE(
            c.wait_handle()
                .map_err(|_| windows::core::Error::from_win32())?
                .as_raw_handle(),
        );
        let path = wide(&long(root).to_string_lossy());
        let h = CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )?;
        let result = (|| {
            let mut buf = [0u32; 16384];
            while !c.stopped() {
                let mut ov = OVERLAPPED::default();
                let mut n = 0;
                if let Err(e) = ReadDirectoryChangesW(
                    h,
                    buf.as_mut_ptr().cast(),
                    65536,
                    true,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_SIZE,
                    None,
                    Some(&mut ov),
                    None,
                ) {
                    if e.code() == ERROR_NOTIFY_ENUM_DIR.to_hresult() {
                        let _ = tx.send(None);
                        continue;
                    }
                    return Err(e);
                }
                let status = WaitForMultipleObjects(&[stop, h], false, INFINITE);
                if status.0 != WAIT_OBJECT_0.0 + 1 {
                    let _ = CancelIoEx(h, Some(&ov));
                    let _ = GetOverlappedResult(h, &ov, &mut n, true);
                    return Ok(());
                }
                if let Err(e) = GetOverlappedResult(h, &ov, &mut n, true) {
                    if e.code() != ERROR_NOTIFY_ENUM_DIR.to_hresult() {
                        return Err(e);
                    }
                    n = 0
                }
                if n == 0 {
                    let _ = tx.send(None);
                    continue;
                }
                let mut i = 0;
                while i + 3 <= n as usize / 4 {
                    let len = buf[i + 2] as usize / 2;
                    if (i + 3) * 4 + len * 2 > n as usize {
                        break;
                    }
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(
                        buf.as_ptr().add(i + 3).cast(),
                        len,
                    ));
                    if tx.try_send(Some(s)).is_err() {
                        let _ = tx.send(None);
                        break;
                    }
                    if buf[i] < 12 {
                        break;
                    }
                    i += buf[i] as usize / 4
                }
            }
            Ok(())
        })();
        let _ = CloseHandle(h);
        result
    }
}
