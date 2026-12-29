use crate::scanner::walker::local;
use std::{collections::HashMap,fs,path::Path,io::{Read,Seek,SeekFrom}};
#[derive(Default)]
pub struct ActivityIndex(HashMap<String,(i64,String)>);
pub fn home()->String{std::env::var("USERPROFILE").unwrap_or_default()}
pub fn modified(p:&Path)->i64{fs::symlink_metadata(p).and_then(|m|m.modified()).map(|t|chrono::DateTime::<chrono::Utc>::from(t).timestamp()).unwrap_or_default()}
impl ActivityIndex{
pub fn parse(&mut self,text:&str,time:i64,source:&str){
for line in text.lines(){let s=line.replace("\\\\","\\").replace('/',"\\").to_lowercase();
for (i,_) in s.match_indices(":\\"){if i>0&&s.as_bytes()[i-1].is_ascii_alphabetic(){let path=s[i-1..].split(['"','\'',';','|']).next().unwrap().trim();for p in Path::new(path).ancestors().take(16){let e=self.0.entry(p.to_string_lossy().into()).or_default();if time>e.0{*e=(time,source.into())}}}}
}}
pub fn load()->Self{let mut a=Self::default();let h=home();let app=std::env::var("APPDATA").unwrap_or_default();
for (base,rel,src) in [(&h,r".claude\projects","Claude"),(&h,r".codex\sessions","Codex"),(&h,r".pi\agent\sessions","pi"),(&h,".bash_history","Bash"),(&app,r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt","PowerShell"),(&app,r"Microsoft\Windows\Recent","Recent")]{
let root=Path::new(base).join(rel);if !local(&root){continue}
for e in walkdir::WalkDir::new(root).into_iter().filter_entry(|e|local(e.path())).flatten().filter(|e|e.file_type().is_file()){
let p=e.path();let t=modified(p);if t<chrono::Utc::now().timestamp()-2592000{continue}
if let Ok(mut f)=fs::File::open(p){let mut b=vec![];let _=(&mut f).take(32768).read_to_end(&mut b);if src=="Recent"{let w:Vec<_>=b.chunks_exact(2).map(|c|u16::from_le_bytes([c[0],c[1]])).collect();a.parse(&String::from_utf16_lossy(&w).replace('\0',"\n"),t,src)}
if f.seek(SeekFrom::End(-65536)).is_ok(){let _=f.take(65536).read_to_end(&mut b);}a.parse(&String::from_utf8_lossy(&b).replace('\0',"\n"),t,src)}
}}
a}
pub fn get(&self,path:&str,t:i64)->(i64,String){self.0.get(&path.to_lowercase()).filter(|e|e.0>t).cloned().unwrap_or((t,"mtime".into()))}
}