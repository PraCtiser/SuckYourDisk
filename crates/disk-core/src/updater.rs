use semver::Version;
use sha2::{Digest, Sha256};
use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
pub fn is_newer(current: &str, latest: &str) -> bool {
    let parse = |s: &str| Version::parse(s.trim().strip_prefix('v').unwrap_or(s.trim()));
    matches!((parse(current),parse(latest)),(Ok(a),Ok(b)) if b.cmp_precedence(&a).is_gt())
}
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .eq_ignore_ascii_case(expected_hex)
}
pub fn repository() -> &'static str {
    option_env!("SMD_RELEASE_REPO").unwrap_or("PraCtiser/SuckYourDisk")
}
pub fn check(current: &str) -> Option<serde_json::Value> {
    let repo = repository();
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let result =
        Command::new(PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\curl.exe"))
            .creation_flags(0x08000000)
            .args([
                "-q",
                "-fsS",
                "--max-time",
                "10",
                "--connect-timeout",
                "4",
                "--max-filesize",
                "2097152",
                &url,
            ])
            .output()
            .ok()?;
    if !result.status.success() {
        return None;
    }
    let release: serde_json::Value = serde_json::from_slice(&result.stdout).ok()?;
    let tag = release["tag_name"].as_str()?;
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    Some(
        serde_json::json!({"latest":tag,"current":current,"newer":is_newer(current,tag),"notes":release["body"].as_str().unwrap_or("").chars().take(4000).collect::<String>()}),
    )
}
