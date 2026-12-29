use crate::{helper_proto::*, scanner::walker::*, tree::*, volume};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Ioctl::*, IO::DeviceIoControl},
};
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Cursor {
    pub usn_journal_id: u64,
    pub next_usn: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Journal {
    pub cursor: Cursor,
    pub first: i64,
}
impl Journal {
    pub fn validate(&self, c: Cursor) -> Result<()> {
        ensure!(self.accepts(c), "Journal reset or truncated");
        Ok(())
    }
    pub fn accepts(&self, c: Cursor) -> bool {
        self.cursor.usn_journal_id == c.usn_journal_id
            && (self.first..=self.cursor.next_usn).contains(&c.next_usn)
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Changes {
    pub cursor: Cursor,
    pub dirs: Vec<String>,
}
pub struct Volume(pub File);
impl Volume {
    pub fn open(root: &str) -> Result<Self> {
        ensure!(
            root.len() == 3 && root.as_bytes()[0].is_ascii_alphabetic() && root.ends_with(":\\"),
            "Invalid mount"
        );
        let name = volume::wide(&format!(r"\\.\{}", &root[..2]));
        unsafe {
            let h = CreateFileW(
                name.as_ptr(),
                GENERIC_READ,
                7,
                null_mut(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error().into());
            }
            Ok(Self(File::from_raw_handle(h)))
        }
    }
    pub(crate) fn ctl<T>(&self, code: u32, input: &T, out: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        unsafe {
            if DeviceIoControl(
                self.0.as_raw_handle(),
                code,
                (input as *const T).cast(),
                size_of::<T>() as _,
                out.as_mut_ptr().cast(),
                out.len() as _,
                &mut n,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(n as _)
    }
    pub fn query(&self) -> Result<Journal> {
        let mut buf = [0; 128];
        let n = self.ctl(FSCTL_QUERY_USN_JOURNAL, &(), &mut buf)?;
        ensure!(n >= size_of::<USN_JOURNAL_DATA_V0>());
        let j = unsafe { buf.as_ptr().cast::<USN_JOURNAL_DATA_V0>().read_unaligned() };
        Ok(Journal {
            cursor: Cursor {
                usn_journal_id: j.UsnJournalID,
                next_usn: j.NextUsn,
            },
            first: j.FirstUsn.max(j.LowestValidUsn),
        })
    }
    fn path(&self, id: u64) -> Result<Option<String>> {
        unsafe {
            let d = FILE_ID_DESCRIPTOR {
                dwSize: size_of::<FILE_ID_DESCRIPTOR>() as _,
                Type: FileIdType,
                Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as _ },
            };
            let h = OpenFileById(
                self.0.as_raw_handle(),
                &d,
                0,
                7,
                null_mut(),
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            );
            if h == INVALID_HANDLE_VALUE {
                let e = io::Error::last_os_error();
                if matches!(e.raw_os_error(), Some(2 | 3 | 5 | 303)) {
                    return Ok(None);
                }
                return Err(e.into());
            }
            let _handle = File::from_raw_handle(h);
            let mut w = vec![0; 32768];
            let n = GetFinalPathNameByHandleW(h, w.as_mut_ptr(), w.len() as _, VOLUME_NAME_NONE)
                as usize;
            ensure!(n > 0 && n < w.len());
            Ok(Some(
                String::from_utf16(&w[..n])?.trim_start_matches('\\').into(),
            ))
        }
    }
    pub fn read(&self, c: Cursor, close: bool) -> Result<Changes> {
        let j = self.query()?;
        j.validate(c)?;
        if j.cursor == c {
            return Ok(Changes {
                cursor: c,
                dirs: vec![],
            });
        }
        let mut input = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: c.next_usn,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: close as _,
            UsnJournalID: c.usn_journal_id,
            ..Default::default()
        };
        let mut parents = HashSet::new();
        let mut buf = vec![0; 1 << 20];
        while input.StartUsn < j.cursor.next_usn {
            let n = match self.ctl(FSCTL_READ_USN_JOURNAL, &input, &mut buf) {
                Err(e) if e.raw_os_error() == Some(ERROR_JOURNAL_ENTRY_DELETED as i32) => {
                    anyhow::bail!("Journal entries deleted")
                }
                n => n?,
            };
            let next = records(&buf[..n], |r| {
                parents.insert(u64at(r, 16));
                ensure!(parents.len() <= 20000, "Journal backlog");
                Ok(())
            })? as i64;
            ensure!(next > input.StartUsn);
            input.StartUsn = next
        }
        let mut dirs = vec![];
        for id in parents {
            if let Some(p) = self.path(id)? {
                dirs.push(p)
            }
        }
        Ok(Changes {
            cursor: Cursor {
                next_usn: input.StartUsn,
                ..c
            },
            dirs,
        })
    }
}
pub(crate) fn u64at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
pub(crate) fn records(b: &[u8], mut f: impl FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    ensure!(b.len() >= 8);
    let mut r = &b[8..];
    while !r.is_empty() {
        ensure!(r.len() >= 60 && r[4..6] == [2, 0], "Invalid USN_RECORD_V2");
        let n = u32::from_le_bytes(r[..4].try_into()?) as usize;
        ensure!((60..=r.len()).contains(&n));
        f(&r[..n])?;
        r = &r[n..]
    }
    Ok(u64at(b, 0))
}
pub fn changes(root: &str, c: Cursor, close: bool) -> Result<Changes> {
    match Volume::open(root) {
        Ok(v) => v.read(c, close),
        Err(_) => match HelperClient::call(Request::ReadUsn {
            mount_point: root.into(),
            journal_id: c.usn_journal_id,
            start_usn: c.next_usn,
        })? {
            Response::Changes(v) => Ok(v),
            _ => anyhow::bail!("USN unavailable"),
        },
    }
}
pub fn catch_up(t: &mut ScanTree, cancel: &CancelToken) -> Result<()> {
    let root = t.path(0);
    ensure!(volume::current(&root)?.id == t.volume_id);
    let c = t.journal.ok_or_else(|| anyhow::anyhow!("No checkpoint"))?;
    let delta = if let Ok(v) = Volume::open(&root) {
        t.engine = crate::models::Engine::MftDirect;
        v.read(c, false)?
    } else {
        t.engine = crate::models::Engine::MftHelper;
        changes(&root, c, false)?
    };
    apply_delta(t, cancel, delta)
}
pub fn apply_delta(t: &mut ScanTree, cancel: &CancelToken, delta: Changes) -> Result<()> {
    let root = t.path(0);
    let old = t.journal.ok_or_else(|| anyhow::anyhow!("No checkpoint"))?;
    ensure!(
        delta.cursor.usn_journal_id == old.usn_journal_id
            && delta.cursor.next_usn >= old.next_usn
            && delta.dirs.len() <= 20000,
        "Stale checkpoint"
    );

    let mut keys = HashSet::new();
    for dir in delta.dirs {
        let path = std::path::Path::new(&root).join(dir);
        if path.starts_with(crate::store::base()) {
            continue;
        }
        if let Some(i) = t.nearest(&path.to_string_lossy()) {
            keys.insert(t.path(i));
        }
    }
    let mut keys = keys.into_iter().collect::<Vec<_>>();
    keys.sort_by_key(String::len);
    for key in keys {
        if let Some(i) = t.find(&key) {
            let keep = super::retained(t, i, false);
            let fresh = scan(&key, &t.volume_id, cancel, &|_, _| {}, &keep)?;
            super::patch(t, i, fresh, &keep)
        }
    }
    t.journal = Some(delta.cursor);
    Ok(())
}
