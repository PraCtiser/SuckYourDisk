use disk_core::{tree::*,models::*,scanner::walker::*,activity::*,reclaim::guards::Guards,recognizers::*,store::ReportStore,volume};
use std::{fs,path::PathBuf,collections::HashSet};
struct Dir(PathBuf);
impl Dir{fn new(name:&str)->Self{let p=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-output").join(format!("{}-{name}-{}",std::process::id(),chrono::Utc::now().timestamp_nanos_opt().unwrap()));fs::create_dir_all(&p).unwrap();Self(p)}
fn root(&self)->&str{self.0.to_str().unwrap()}
fn scan(&self)->ScanTree{scan(self.root(),"vol",&CancelToken::default(),&|_,_|{},&[]).unwrap()}}
impl Drop for Dir{fn drop(&mut self){assert!(self.0.starts_with(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test-output")));fs::remove_dir_all(&self.0).unwrap()}}
#[test]fn compact_snapshot(){
let dir=Dir::new("tree");let p=&dir.0;fs::create_dir_all(p.join("node_modules/pkg")).unwrap();
for(name,n)in[("small",999),("Cargo.toml",10),("node_modules/pkg/b",800),("large",1048576)]{fs::write(p.join(name),vec![1;n]).unwrap()}
let t=dir.scan();assert_eq!(t.nodes.len(),4);assert_eq!(t.size(0),1048576+1809);assert_eq!(t.nodes[0].files,4);
let id=t.nearest(p.join("node_modules/pkg/b").to_str().unwrap()).unwrap();assert_eq!(t.size(id),800);assert_eq!(t.nodes[id].flags,SM_F_COLLAPSED);assert_eq!(t.nodes[0].marks,SM_M_CARGO|SM_M_NODE_MODULES);
let file=p.join("snap");t.save_to_file(&file).unwrap();let tree=ScanTree::load_from_file(&file).unwrap();assert_eq!(tree.path(id),t.path(id));assert_eq!(tree.size(0),t.size(0));fs::write(&file,b"badheader").unwrap();assert!(ScanTree::load_from_file(&file).is_err())}
#[test]fn protected(){for p in [r"C:\",r"C:\Windows\a",r"C:\Program Files\app",r"D:\.git\config",r"D:\OneDrive\a",r"D:\.ssh",r"C:\a\..\b"]{assert!(Guards::check(p).is_err())}
let d=Dir::new("safe");assert!(Guards::check(d.root()).is_ok());let secret=d.0.join(".gnupg");fs::create_dir(&secret).unwrap();assert!(Guards::check(secret.to_str().unwrap()).is_err())}
#[test]fn junction(){let d=Dir::new("junction");let path=d.0.join("loop");
let status=std::process::Command::new("powershell.exe").args(["-NoProfile","-Command","New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_ROOT -ErrorAction Stop | Out-Null"]).env("TEST_LINK",&path).env("TEST_ROOT",&d.0).status().unwrap();assert!(status.success());assert!(Guards::check(path.to_str().unwrap()).is_err());assert!(scan(path.to_str().unwrap(),"v",&CancelToken::default(),&|_,_|{},&[]).is_err());assert_eq!(d.scan().nodes.len(),1)}
#[test]fn coverage(){
let mut r=DemoData::report();assert_eq!(r.things.len(),9);let child=r.things[1].items[0].id.clone();let parent=r.things[0].items[0].id.clone();r.things[0].items[0].covers.push(child.clone());r.things[2].items[0].tier=Tier::Erase;
let ids=Planner::bulk_items(&r.things);assert!(!ids.contains(&parent));assert!(!ids.contains(&r.things[2].items[0].id));assert!(!ids.contains(&r.things[8].items[0].id));let plan=Planner::plan(&r.things,&HashSet::from([child,parent]));assert_eq!(plan.items.len(),1);assert_eq!(plan.estimate,12<<30)}
#[test]fn activity(){let mut a=ActivityIndex::default();a.parse(r#"{"cwd":"D:\\dev\\Test\\src"}"#,100,"Codex");a.parse("cd D:/Dev/Test",80,"Bash");assert_eq!(a.get(r"D:\DEV\Test",2),(100,"Codex".into()));assert_eq!(a.get(r"D:\DEV\Test",120).0,120)}
#[test]fn project(){
let d=Dir::new("project");for file in ["package.json","pnpm-lock.yaml"]{fs::write(d.0.join(file),b"{}").unwrap()}
fs::create_dir(d.0.join("node_modules")).unwrap();fs::write(d.0.join("node_modules/temp"),b"123").unwrap();let mut t=d.scan();t.nodes[0].modified=1;t.nodes[0].marks|=SM_M_GIT;
let r=report(&t,volume::current(d.root()).unwrap());let i=&r.things[0].items[0];assert_eq!(i.restore,"pnpm install");assert!(i.preselected);assert_eq!(i.tier,Tier::Regenerable)}
#[test]fn sqlite(){let d=Dir::new("sql");let db=ReportStore::at(d.0.clone()).unwrap();let mut r=DemoData::report();r.created_at=chrono::Utc::now().timestamp()-86400;let tree=ScanTree::default();db.save(&r,&tree).unwrap();r.things[0].bytes+=50;r.created_at+=86400;db.save(&r,&tree).unwrap();assert_eq!(db.latest().unwrap(),r);let days=db.history("demo",5).unwrap();assert_eq!(days.len(),2);assert_eq!(db.detail("demo",&days[1].day).unwrap().changes[0].delta,50)}
#[test]fn cancel(){let c=CancelToken::default();c.stop();let d=Dir::new("cancel");assert!(scan(d.root(),"",&c,&|_,_|{},&[]).is_err())}

#[test]fn live_patch(){
use std::{sync::{Arc,RwLock,mpsc},thread,time::Duration};
let d=Dir::new("live");let t=Arc::new(RwLock::new(d.scan()));let c=CancelToken::default();let (tx,rx)=mpsc::channel();let first=t.read().unwrap();thread::scope(|scope|{scope.spawn(||assert!(t.try_read().is_ok()));});drop(first);let tree=t.clone();let cancel=c.clone();
let listener=thread::spawn(move||disk_core::live::LiveIndex::run(tree,cancel,||{let _=tx.send(());}));
thread::sleep(Duration::from_millis(550));fs::write(d.0.join("new"),b"12345").unwrap();
let result=rx.recv_timeout(Duration::from_secs(10));c.stop();listener.join().unwrap();result.unwrap();let tree=t.read().unwrap();assert!(tree.tree_revision>0);assert_eq!(tree.size(0),5)}
#[test]fn tracked_fails_closed(){
let d=Dir::new("git");let target=d.0.join("target");fs::create_dir(&target).unwrap();fs::write(target.join("source.rs"),"fn main() {}").unwrap();
let p=target.to_str().unwrap();let check=disk_core::reclaim::guards::untracked;
let git=|args:&[&str]|std::process::Command::new("git").current_dir(&d.0).args(args).output().unwrap().status.success();
assert!(git(&["init","-q"]));assert!(check(p));assert!(git(&["add","-f","target/source.rs"]));assert!(!check(p));
let plan=CleanPlan{items:vec![ReclaimItem{path:p.into(),action:Some(ReclaimAction::Delete{path:p.into()}),..Default::default()}],estimate:1};
let run=disk_core::reclaim::executor::execute(plan,&CancelToken::default(),false,|_|{});assert_eq!(run.rows[0].state,CleanRowState::Failed);assert!(target.join("source.rs").exists())}
