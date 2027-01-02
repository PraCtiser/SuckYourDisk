use std::io::{self, ErrorKind};
use winreg::{enums::*, RegKey};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

fn optional<T>(value: io::Result<T>) -> io::Result<Option<T>> {
    match value {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

pub const FLAG: &str = "--autostart";

fn command_line(path: &str) -> String {
    format!(r#""{path}" {FLAG}"#)
}

#[test]
fn quoted_command() {
    assert_eq!(
        command_line("C:/My Apps/disk.exe"),
        r#""C:/My Apps/disk.exe" --autostart"#
    );
}

fn configure(name: &str, enabled: Option<bool>) -> io::Result<&'static str> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let exe = std::env::current_exe()?;
    let path = exe
        .to_str()
        .ok_or_else(|| io::Error::from(ErrorKind::InvalidData))?;
    let command = command_line(path);
    let legacy = format!(r#""{path}""#);
    let read = || {
        optional(
            user.open_subkey(RUN)
                .and_then(|key| key.get_value::<String, _>(name)),
        )
    };
    let blocked = optional(
        user.open_subkey(APPROVED)
            .and_then(|key| key.get_raw_value(name)),
    )?
    .is_some_and(|v| matches!(v.bytes.first(), Some(3 | 7)));
    if let Some(on) = enabled {
        if on {
            if command.encode_utf16().count() >= 260 {
                return Err(io::Error::from_raw_os_error(206));
            }
            let (key, _) = user.create_subkey(RUN)?;
            key.set_value(name, &command)?;
        } else if read()?
            .is_some_and(|v| v.eq_ignore_ascii_case(&command) || v.eq_ignore_ascii_case(&legacy))
        {
            user.open_subkey_with_flags(RUN, KEY_SET_VALUE)?
                .delete_value(name)?;
        }
    }
    let value = read()?;
    Ok(match value {
        None => "off",
        Some(v) if v.eq_ignore_ascii_case(&legacy) => "legacy",
        Some(v) if !v.eq_ignore_ascii_case(&command) => "other",
        Some(_) if blocked => "blocked",
        Some(_) => "on",
    })
}

#[tauri::command]
pub fn login_startup(enabled: Option<bool>) -> Result<&'static str, String> {
    configure("SuckYourDisk", enabled).map_err(|e| e.to_string())
}

#[test]
fn login_roundtrip() {
    let name = format!("SuckYourDiskTest-{}", std::process::id());
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN, KEY_READ | KEY_SET_VALUE)
        .unwrap();
    assert_eq!(configure(&name, None).unwrap(), "off");
    struct Cleanup(RegKey, String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = self.0.delete_value(&self.1);
        }
    }
    let guard = Cleanup(key, name.clone());
    assert_eq!(configure(&name, Some(true)).unwrap(), "on");
    assert_eq!(
        guard.0.get_value::<String, _>(&name).unwrap(),
        command_line(std::env::current_exe().unwrap().to_str().unwrap())
    );
    assert_eq!(configure(&name, None).unwrap(), "on");
    assert_eq!(configure(&name, Some(false)).unwrap(), "off");
    assert_eq!(configure(&name, None).unwrap(), "off");
}
