use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
pub const SM_F_COLLAPSED: u32 = 1;
pub const SM_F_DENIED: u32 = 2;
pub const SM_F_DATALESS: u32 = 4;
pub const SM_F_STALE: u32 = 8;
pub const SM_M_GIT: u32 = 1 << 0;
pub const SM_M_PACKAGE_JSON: u32 = 1 << 1;
pub const SM_M_PNPM: u32 = 1 << 2;
pub const SM_M_YARN: u32 = 1 << 3;
pub const SM_M_BUN: u32 = 1 << 4;
pub const SM_M_PYPROJECT: u32 = 1 << 5;
pub const SM_M_REQUIREMENTS: u32 = 1 << 6;
pub const SM_M_CARGO: u32 = 1 << 7;
pub const SM_M_GO: u32 = 1 << 8;
pub const SM_M_CSPROJ: u32 = 1 << 9;
pub const SM_M_SLN: u32 = 1 << 10;
pub const SM_M_CMAKE: u32 = 1 << 11;
pub const SM_M_CACHEDIR: u32 = 1 << 12;
pub const SM_M_NODE_MODULES: u32 = 1 << 13;
pub const SM_M_VENV: u32 = 1 << 14;
pub const SM_M_TARGET: u32 = 1 << 15;
pub const SM_M_DIST: u32 = 1 << 16;
pub const SM_M_BUILD: u32 = 1 << 17;
pub const SM_M_OUT: u32 = 1 << 18;
pub const SM_M_BIN: u32 = 1 << 19;
pub const SM_M_OBJ: u32 = 1 << 20;
pub const SM_M_VIDEO_FILES: u32 = 1 << 21;
pub const SM_M_IMAGE_SEQUENCE: u32 = 1 << 22;
pub const SM_M_PYVENV: u32 = 1 << 23;
pub const SM_M_NEXT: u32 = 1 << 24;
pub const SM_M_DOCKER: u32 = 1 << 25;
pub const SM_M_MODEL_WEIGHTS: u32 = 1 << 26;
pub fn collapsed(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "node_modules"
            | ".git"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".next"
            | ".nuxt"
            | ".build"
            | "target"
            | "pods"
            | "deriveddata"
            | "obj"
            | ".vs"
            | "packages"
    )
}
pub fn mark(s: &str) -> u32 {
    let s = s.to_ascii_lowercase();
    match s.as_str() {
        ".git" => SM_M_GIT,
        "package.json" => SM_M_PACKAGE_JSON,
        "pnpm-lock.yaml" => SM_M_PNPM,
        "yarn.lock" => SM_M_YARN,
        "bun.lockb" => SM_M_BUN,
        "pyproject.toml" => SM_M_PYPROJECT,
        "requirements.txt" => SM_M_REQUIREMENTS,
        "cargo.toml" => SM_M_CARGO,
        "go.mod" => SM_M_GO,
        _ if s.ends_with(".csproj") => SM_M_CSPROJ,
        _ if s.ends_with(".sln") => SM_M_SLN,
        "cmakelists.txt" => SM_M_CMAKE,
        "cachedir.tag" => SM_M_CACHEDIR,
        "node_modules" => SM_M_NODE_MODULES,
        ".venv" => SM_M_VENV,
        "target" => SM_M_TARGET,
        "dist" => SM_M_DIST,
        "build" => SM_M_BUILD,
        "out" => SM_M_OUT,
        "bin" => SM_M_BIN,
        "obj" => SM_M_OBJ,
        _ if s.ends_with(".mp4") => SM_M_VIDEO_FILES,
        _ if s.ends_with(".png") => SM_M_IMAGE_SEQUENCE,
        "pyvenv.cfg" => SM_M_PYVENV,
        ".next" => SM_M_NEXT,
        "dockerfile" => SM_M_DOCKER,
        _ if s.ends_with(".gguf") => SM_M_MODEL_WEIGHTS,
        "venv" => SM_M_VENV,
        "docker" => SM_M_DOCKER,
        _ => match s.rsplit('.').next().unwrap() {
            "mkv" | "mov" | "avi" => SM_M_VIDEO_FILES,
            "jpg" | "jpeg" | "tga" | "tif" | "tiff" | "dpx" | "bmp" | "exr" => SM_M_IMAGE_SEQUENCE,
            "safetensors" | "pth" => SM_M_MODEL_WEIGHTS,
            _ => 0,
        },
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct SmNode {
    pub name: String,
    pub dir: bool,
    pub directory_id: Option<u64>,
    pub bytes: u64,
    pub logical: u64,
    pub files: u64,
    pub modified: i64,
    pub flags: u32,
    pub marks: u32,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct ScanTree {
    pub accounting:
        std::sync::Mutex<std::collections::HashMap<usize, crate::scanner::shared::Summary>>,
    pub engine: crate::models::Engine,
    pub journal: Option<crate::live::usn::Cursor>,
    pub volume_id: String,
    pub nodes: Vec<SmNode>,
    pub tree_revision: u64,
    pub denied: u64,
    pub vacant: Vec<usize>,
}
impl ScanTree {
    pub fn add(&mut self, mut n: SmNode, p: Option<usize>) -> usize {
        let id = self.vacant.pop().unwrap_or(self.nodes.len());
        n.parent = p;
        if let Some(i) = p {
            self.nodes[i].children.push(id)
        }
        if id == self.nodes.len() {
            self.nodes.push(n)
        } else {
            self.nodes[id] = n
        }
        id
    }
    pub fn path(&self, mut i: usize) -> String {
        let mut parts = vec![];
        while let Some(p) = self.parent(i) {
            parts.push(&self.nodes[i].name);
            i = p
        }
        let mut path = PathBuf::from(&self.nodes[i].name);
        path.extend(parts.into_iter().rev());
        path.to_string_lossy().into()
    }
    pub fn parent(&self, i: usize) -> Option<usize> {
        self.nodes[i].parent
    }
    pub fn children(&self, i: usize) -> &[usize] {
        &self.nodes[i].children
    }
    pub fn sorted_children(&self, i: usize) -> Vec<usize> {
        let mut c = self.children(i).to_vec();
        c.sort_unstable_by_key(|i| std::cmp::Reverse(self.size(*i)));
        c
    }
    pub fn size(&self, i: usize) -> u64 {
        self.nodes[i].bytes
    }
    fn lookup(&self, s: &str, near: bool) -> Option<usize> {
        let path = s.to_lowercase();
        let root = self.nodes.first()?.name.to_lowercase();
        let mut i = 0;
        for c in Path::new(&path).strip_prefix(root).ok()?.iter() {
            match self
                .children(i)
                .iter()
                .find(|j| self.nodes[**j].name.to_lowercase() == c.to_string_lossy())
            {
                Some(j) => i = *j,
                None if near => break,
                _ => return None,
            }
        }
        Some(i)
    }
    pub fn find(&self, s: &str) -> Option<usize> {
        self.lookup(s, false)
    }
    pub fn nearest(&self, s: &str) -> Option<usize> {
        self.lookup(s, true)
    }
    pub fn update_node_and_ancestors(
        &mut self,
        mut i: usize,
        old: (u64, u64, u64),
        new: (u64, u64, u64),
    ) {
        loop {
            let n = &mut self.nodes[i];
            n.bytes = n.bytes - old.0 + new.0;
            n.logical = n.logical - old.1 + new.1;
            n.files = n.files - old.2 + new.2;
            if let Some(p) = n.parent {
                i = p
            } else {
                break;
            }
        }
        self.tree_revision += 1
    }
    pub fn save_to_file(&self, p: &Path) -> anyhow::Result<()> {
        let mut w = BufWriter::new(File::create(p)?);
        w.write_all(b"SMDIDXW1\x03")?;
        bincode::serialize_into(&mut w, self)?;
        w.flush()?;
        Ok(())
    }
    pub fn load_from_file(p: &Path) -> anyhow::Result<Self> {
        let mut r = BufReader::new(File::open(p)?);
        let mut h = [0; 9];
        r.read_exact(&mut h)?;
        anyhow::ensure!(&h == b"SMDIDXW1\x03");
        Ok(bincode::deserialize_from(r)?)
    }
}
