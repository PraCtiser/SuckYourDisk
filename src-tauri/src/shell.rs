use disk_core::{scanner::walker::local, volume::wide};
use windows::{
    core::PCWSTR,
    Win32::{Foundation::SIZE, Graphics::Gdi::*, System::Com::*, UI::Shell::*},
};
pub fn reveal(p: &str) -> Result<(), String> {
    unsafe {
        let mut pidl = std::ptr::null_mut();
        let w = wide(p);
        SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None)
            .map_err(|e| e.to_string())?;
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl.cast()));
        r.map_err(|e| e.to_string())
    }
}
pub fn image(p: &str) -> Option<Vec<u8>> {
    if !local(std::path::Path::new(p)) {
        return None;
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let result = (|| {
            let path = wide(p);
            let f: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
            let b = f
                .GetImage(SIZE { cx: 128, cy: 128 }, SIIGBF_RESIZETOFIT)
                .ok()?;
            let mut bm = BITMAP::default();
            GetObjectW(
                b.into(),
                size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            );
            let (w, h) = (bm.bmWidth, bm.bmHeight);
            if w <= 0 || h <= 0 || w > 1024 || h > 1024 {
                let _ = DeleteObject(b.into());
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut data = vec![0u8; (w * h * 4) as usize];
            let dc = GetDC(None);
            let rows = GetDIBits(
                dc,
                b,
                0,
                h as u32,
                Some(data.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            let _ = DeleteObject(b.into());
            if rows != h {
                return None;
            }
            let opaque = data.chunks_exact(4).all(|p| p[3] == 0);
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2);
                if opaque {
                    px[3] = 255
                }
            }
            let mut bytes = vec![];
            let mut enc = png::Encoder::new(&mut bytes, w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header().ok()?.write_image_data(&data).ok()?;
            Some(bytes)
        })();
        CoUninitialize();
        result
    }
}
use super::{KindIndex, ScanTree};
use std::{
    collections::VecDeque,
    sync::{mpsc, Arc, Mutex, OnceLock, RwLock},
};
use tauri::UriSchemeResponder;
type Access = (Arc<KindIndex>, Arc<RwLock<ScanTree>>);
static ACCESS: RwLock<Vec<(String, Access)>> = RwLock::new(Vec::new());
static CACHE: Mutex<VecDeque<(String, Vec<u8>)>> = Mutex::new(VecDeque::new());
pub(super) fn publish(access: Vec<(String, Access)>) {
    let mut current = ACCESS.write().unwrap();
    *current = access;
    CACHE.lock().unwrap().clear();
}
fn respond(res: UriSchemeResponder, data: Option<Vec<u8>>) {
    res.respond(
        tauri::http::Response::builder()
            .status(if data.is_some() { 200 } else { 404 })
            .header("Content-Type", "image/png")
            .header("Cache-Control", "no-store")
            .body(data.unwrap_or_default())
            .unwrap(),
    )
}
type Job = (String, UriSchemeResponder, Access);
fn workers() -> mpsc::SyncSender<Job> {
    let (tx, rx) = mpsc::sync_channel::<Job>(256);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..4 {
        let rx = rx.clone();
        std::thread::spawn(move || loop {
            let job = rx.lock().unwrap().recv();
            let Ok((path, res, (index, tree))) = job else {
                break;
            };
            let valid = || {
                ACCESS
                    .read()
                    .unwrap()
                    .iter()
                    .any(|(_, (i, t))| Arc::ptr_eq(i, &index) && Arc::ptr_eq(t, &tree))
            };
            if !valid()
                || (!index.items.contains_key(&path) && tree.read().unwrap().find(&path).is_none())
            {
                respond(res, None);
                continue;
            }
            let data = image(&path);
            let current = ACCESS.read().unwrap();
            if !current
                .iter()
                .any(|(_, (i, t))| Arc::ptr_eq(i, &index) && Arc::ptr_eq(t, &tree))
            {
                drop(current);
                respond(res, None);
                continue;
            }
            if let Some(png) = &data {
                let mut cache = CACHE.lock().unwrap();
                if cache.len() >= 256 {
                    cache.pop_front();
                }
                cache.push_back((path, png.clone()));
            }
            drop(current);
            respond(res, data)
        });
    }
    tx
}
pub fn request(path: String, res: UriSchemeResponder) {
    static POOL: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
    if !std::path::Path::new(&path).is_absolute() {
        return respond(res, None);
    }
    let current = ACCESS.read().unwrap();
    let Some(access) = current
        .iter()
        .find(|(root, _)| std::path::Path::new(&path).starts_with(root))
        .map(|(_, a)| a.clone())
    else {
        drop(current);
        return respond(res, None);
    };
    let cached = CACHE
        .lock()
        .unwrap()
        .iter()
        .find(|(p, _)| p == &path)
        .map(|(_, data)| data.clone());
    drop(current);
    if cached.is_some() {
        return respond(res, cached);
    }
    if let Err(
        mpsc::TrySendError::Full((_, res, _)) | mpsc::TrySendError::Disconnected((_, res, _)),
    ) = POOL.get_or_init(workers).try_send((path, res, access))
    {
        respond(res, None)
    }
}
