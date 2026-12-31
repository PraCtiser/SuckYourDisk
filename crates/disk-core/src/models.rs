use serde::{Deserialize, Serialize};
macro_rules! model {($($t:tt)*)=>{#[derive(Debug,Clone,Serialize,Deserialize,PartialEq)] #[serde(rename_all="camelCase",rename_all_fields="camelCase")] pub enum $($t)*}}
macro_rules! data {($n:ident {$( $(#[$attr:meta])* $k:ident:$t:ty),*})=>{#[derive(Debug,Clone,Serialize,Deserialize,Default,PartialEq)] #[serde(rename_all="camelCase")] #[serde(default)] pub struct $n {$( $(#[$attr])* pub $k:$t),*}}}
model!(ThingKind {
    Project,
    Media,
    DevCache,
    Model,
    LargeFile,
    App,
    AppData,
    Browser,
    System
});
model!(Tier {
    Lossless,
    Regenerable,
    Yours,
    Erase,
    Guide
});
model!(ReclaimAction{Browser{browser:String,path:String,table:String},Application{key:String,uninstall:bool,paths:Vec<String>},Frames{paths:Vec<String>,matched:bool},Delete{path:String},DeleteAll{paths:Vec<String>},Trash{path:String},TrashAll{paths:Vec<String>},Command{program:String,args:Vec<String>,cwd:String,label:String,target_paths:Vec<String>},Compound{actions:Vec<Self>}});
model!(LiveState {
    Off,
    CatchingUp,
    Live
});
model!(ScanPhase{Idle,Loading,Scanning{files:u64,bytes:u64},Recognizing{files:u64,bytes:u64},Saving{files:u64,bytes:u64},Cleaning{current:String,done:usize,total:usize}});
pub type ScanProgress = ScanPhase;
model!(CleanRunState {
    Running,
    Stopped,
    Finished
});
model!(CleanRowState {
    Pending,
    Running,
    Done,
    Failed
});
macro_rules! initial {($($n:ident:$v:ident),*)=>{$(impl Default for $n{fn default()->Self{Self::$v}})*}}
initial!(ThingKind:System,Tier:Guide,LiveState:Off,ScanPhase:Idle,CleanRunState:Running,CleanRowState:Pending);
data!(ReclaimItem{#[serde(skip)] shared:Option<Vec<crate::scanner::shared::Link>>,#[serde(skip)] unshared:Option<u64>,id:String,label:String,reason:String,restore:String,path:String,bytes:u64,estimate:u64,estimate_is_lower_bound:bool,records:u64,tier:Tier,preselected:bool,covers:Vec<String>,warnings:Vec<String>,app:String,action:Option<ReclaimAction>});
data!(Thing{id:String,kind:ThingKind,title:String,path:String,bytes:u64,reclaimable:u64,detail:String,last_active:i64,activity_source:String,items:Vec<ReclaimItem>});
data!(VolumeInfo {
    id: String,
    name: String,
    mount_point: String,
    fs_type: String,
    total: u64,
    used: u64,
    free: u64,
    is_removable: bool,
    is_system: bool
});
data!(Report{engine:Engine,created_at:i64,volume_id:String,volume:VolumeInfo,things:Vec<Thing>,user_files:u64,applications:u64,scanned_files:u64,logical_bytes:u64,scanned_bytes:u64,denied_dirs:u64,root:String});
data!(CleanPlan{items:Vec<ReclaimItem>,estimate:u64});
data!(CleanRow {
    item: ReclaimItem,
    state: CleanRowState,
    error: String,
    freed: u64
});
data!(CleanRunSnapshot{state:CleanRunState,rows:Vec<CleanRow>,freed:u64});
data!(DayPoint {
    project: u64,
    media: u64,
    dev_cache: u64,
    model: u64,
    app_data: u64,
    day: String,
    used: u64,
    free: u64
});
data!(DayDetail{previous_day:Option<String>,day:String,changes:Vec<ThingChange>});
data!(ThingChange {
    thing_id: String,
    kind: ThingKind,
    bytes: u64,
    before: u64,
    is_new: bool,
    title: String,
    delta: i64
});
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Copy)]
pub enum Engine {
    #[default]
    Walker,
    MftDirect,
    MftHelper,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub auto_scan: bool,
    pub selected_volumes: Vec<String>,
    pub auto_update: bool,
    pub theme: String,
    pub language: String,
    pub close_to_tray_destroy_webview: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_scan: false,
            selected_volumes: vec![],
            auto_update: true,
            theme: String::new(),
            language: String::new(),
            close_to_tray_destroy_webview: true,
        }
    }
}
pub struct DemoData;
