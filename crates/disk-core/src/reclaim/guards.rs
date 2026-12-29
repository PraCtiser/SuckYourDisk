use std::{path::Path,process::Command,os::windows::process::CommandExt};
use anyhow::{Result,ensure};
use crate::scanner::walker::{local,long};
pub struct Guards;
impl Guards{
pub fn check(s:&str)->Result<()>{
let lower=s.to_lowercase();let p=Path::new(&lower);
ensure!(p.is_absolute()&&lower.as_bytes().get(1)==Some(&b':')&&p.parent().is_some()&&!lower[2..].contains([':', '/', '\0'])&&!lower.split('\\').any(|s|s.ends_with(['.',' '])||s.contains('~')),"Invalid path");
for c in p.iter(){let v=c.to_string_lossy();ensure!(!matches!(v.as_ref(),"windows"|"program files"|"program files (x86)"|"system volume information"|".ssh"|".gnupg"|".git"|"$recycle.bin"|"users" if v=="users"&&p.ends_with("users") || v!="users")&&!["onedrive","dropbox","icloud"].iter().any(|s|v.starts_with(s)),"Protected path")}
for key in ["OneDrive","OneDriveCommercial","OneDriveConsumer","USERPROFILE","SystemRoot","ProgramData"]{if let Ok(v)=std::env::var(key){let v=v.to_lowercase();ensure!(!Path::new(&v).starts_with(p)&&(key=="USERPROFILE"||!p.starts_with(v)),"Protected root")}}
ensure!(local(&long(s)),"Link, offline or unavailable");Ok(())}
}
fn git(dir:&str,op:&str,name:&str)->Option<std::process::Output>{
Command::new("git.exe").creation_flags(0x08000000).args(["--literal-pathspecs","-c","core.fsmonitor=false","-C",dir,op,"--",name]).output().ok()}
pub fn ignored(dir:&str,name:&str)->bool{git(dir,"check-ignore",name).is_some_and(|o|o.status.success())}
pub fn untracked(p:&str)->bool{let p=Path::new(p);git(&p.parent().unwrap().to_string_lossy(),"ls-files",&p.file_name().unwrap().to_string_lossy()).is_some_and(|o|o.status.success()&&o.stdout.is_empty())}
