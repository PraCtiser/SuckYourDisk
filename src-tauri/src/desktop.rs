use super::*;
use tauri::{
    menu::MenuBuilder,
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    WebviewUrl, WebviewWindowBuilder,
};
#[tauri::command]
pub async fn open_main(app: AppHandle) -> Result<(), String> {
    show_main(app)
}
fn show_main(app: AppHandle) -> Result<(), String> {
    if EXITING.load(SeqCst) {
        return Ok(());
    }
    let w = if let Some(w) = app.get_webview_window("main") {
        w
    } else {
        WebviewWindowBuilder::from_config(&app, &app.config().app.windows[0])
            .map_err(err)?
            .build()
            .map_err(err)?
    };
    let _ = w.unminimize();
    w.show().map_err(err)?;
    w.set_focus().map_err(err)
}
#[tauri::command]
pub async fn helper_status() -> Value {
    tauri::async_runtime::spawn_blocking(disk_core::helper_proto::HelperClient::status)
        .await
        .unwrap_or_default()
}
fn popup(app: &AppHandle, point: tauri::PhysicalPosition<f64>) -> tauri::Result<()> {
    let w = if let Some(w) = app.get_webview_window("tray") {
        w
    } else {
        WebviewWindowBuilder::new(app, "tray", WebviewUrl::App("index.html?view=tray".into()))
            .inner_size(280., 238.)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .build()?
    };
    if let Some(m) = app.monitor_from_point(point.x, point.y)? {
        let area = m.work_area();
        let s = m.scale_factor();
        let x = area.position.x as f64;
        let y = area.position.y as f64;
        let left = (point.x - 140. * s)
            .min(x + area.size.width as f64 - 280. * s - 6.)
            .max(x + 6.);
        let top = (point.y - 248. * s)
            .min(y + area.size.height as f64 - 238. * s - 6.)
            .max(y + 6.);
        w.set_position(tauri::PhysicalPosition::new(left as i32, top as i32))?
    }
    w.show()?;
    w.set_focus()
}
// An auto-reset event remembers a launch even before setup finishes.
pub struct Instance(windows::Win32::Foundation::HANDLE);
// The waiter exclusively owns the kernel handle after setup.
unsafe impl Send for Instance {}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
impl Instance {
    pub fn acquire(silent: bool) -> Option<Self> {
        use windows::Win32::{Foundation::*, System::Threading::*};
        unsafe {
            let event = Self(
                CreateEventW(
                    None,
                    false,
                    false,
                    windows::core::w!("Local\\com.suckyourdisk.desktop.open"),
                )
                .expect("startup event"),
            );
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if !silent {
                    let _ = SetEvent(event.0);
                }
                return None;
            }
            Some(event)
        }
    }
    fn listen(self, app: AppHandle) {
        use windows::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::*};
        while unsafe { WaitForSingleObject(self.0, INFINITE) } == WAIT_OBJECT_0 {
            let a = app.clone();
            if app
                .run_on_main_thread(move || {
                    let _ = show_main(a);
                })
                .is_err()
            {
                break;
            }
        }
    }
}

pub fn setup(
    app: &mut tauri::App,
    silent: bool,
    instance: Instance,
) -> Result<(), Box<dyn std::error::Error>> {
    let menu = MenuBuilder::new(app)
        .text("open", "打开 SuckYourDisk")
        .text("scan", "立即扫描")
        .separator()
        .text("exit", "退出")
        .build()?;
    let tray = TrayIconBuilder::with_id("disk")
        .icon(tauri::include_image!("icons/tray.png"))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("SuckYourDisk")
        .on_menu_event(|a, e| match e.id().as_ref() {
            "open" => {
                let _ = show_main(a.clone());
            }
            "scan" => {
                let app = a.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    rescan_current_sync(app.clone(), app.state())
                });
            }
            "exit" => request_exit(a),
            _ => (),
        })
        .on_tray_icon_event(move |tray, e| {
            if EXITING.load(SeqCst) {
                return;
            }
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = e
            {
                let app = tray.app_handle();
                if silent && app.get_webview_window("main").is_none() {
                    let _ = show_main(app.clone());
                } else {
                    let _ = popup(app, position);
                }
            }
        })
        .build(app)?;
    drop(tray);
    if !silent {
        show_main(app.handle().clone())?;
    }
    let handle = app.handle().clone();
    thread::spawn(move || instance.listen(handle));
    let a = app.handle().clone();
    thread::spawn(move || devices(a));
    let a = app.handle().clone();
    thread::spawn(move || {
        if silent {
            let delay = std::env::var("SUCK_YOUR_DISK_AUTOSTART_DELAY_SECS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(45);
            thread::sleep(std::time::Duration::from_secs(delay));
            if TRAY_STOP.load(SeqCst) {
                return;
            }
        }
        let settings = {
            let state = a.state::<Shared>();
            let m = state.lock().unwrap();
            if m.demo {
                return;
            }
            m.settings.clone()
        };
        let scan = if silent {
            matches!(login::login_startup(None), Ok("on"))
        } else {
            settings.auto_scan
        };
        if scan {
            let ids = if settings.selected_volumes.is_empty() {
                volume::list()
                    .into_iter()
                    .filter(|v| v.is_system)
                    .map(|v| v.id)
                    .collect()
            } else {
                settings.selected_volumes
            };
            let _ = begin_startup(a.clone(), ids, silent);
        }
        let mut last_day = disk_core::store::today();
        let _ = TRAY_THREAD.set(thread::current());
        let mut previous = None;
        while !TRAY_STOP.load(SeqCst) {
            let day = disk_core::store::today();
            if day != last_day {
                let snapshots = {
                    let state = a.state::<Shared>();
                    let m = state.lock().unwrap();
                    m.slots
                        .values()
                        .filter(|p| p.live)
                        .filter_map(|p| p.durable.clone())
                        .collect::<Vec<_>>()
                };
                for r in snapshots {
                    if let Ok(v) = volume::current(&r.root) {
                        let _ = ReportStore::open().and_then(|db| db.roll_day(&r, &v));
                    }
                }
                last_day = day;
            }
            let info = {
                let state = a.state::<Shared>();
                let info = state
                    .lock()
                    .ok()
                    .and_then(|m| m.report.as_ref().map(|r| (r.volume.free, m.live.clone())));
                info
            };
            if let Some((free, live)) = info.filter(|x| Some(x) != previous.as_ref()) {
                previous = Some((free, live.clone()));
                let app = a.clone();
                let _ = a.run_on_main_thread(move || {
                    if !TRAY_STOP.load(SeqCst) {
                        if let Some(icon) = app.tray_by_id("disk") {
                            let _ = icon.set_tooltip(Some(format!(
                                "SuckYourDisk · {:.1} GiB 可用 · {:?}",
                                free as f64 / 1073741824.,
                                live
                            )));
                        }
                    }
                });
            }
            thread::park_timeout(std::time::Duration::from_secs(60));
        }
    });
    Ok(())
}
use windows_sys::Win32::{
    Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
};
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        DEVICES_HWND.store(std::ptr::null_mut(), SeqCst);
        PostQuitMessage(0);
        return 0;
    }
    if !TRAY_STOP.load(SeqCst) && msg == WM_DEVICECHANGE && matches!(w, 0x8000 | 0x8004) {
        if let Some(a) = APP.get() {
            let a = a.clone();
            thread::spawn(move || {
                let _ = a.emit("volumes-changed", ());
                let volumes = volume::list();
                let s = a.state::<Shared>();
                let mut m = s.lock().unwrap();
                if m.demo {
                    return;
                }
                m.slots.retain(|id, p| {
                    let present = volumes.iter().any(|v| {
                        &v.id == id && p.report.as_ref().is_none_or(|r| v.mount_point == r.root)
                    });
                    if !present {
                        p.cancel.stop()
                    }
                    present
                });
                if !m.slots.contains_key(&m.scope) {
                    m.scope = ALL.into()
                }
                m.project();
                drop(m);
                update(&a);
            });
        }
    }
    DefWindowProcW(h, msg, w, l)
}
// A message-only HWND would miss broadcast WM_DEVICECHANGE.
fn devices(a: AppHandle) {
    unsafe {
        let _ = APP.set(a);
        let name = volume::wide("SuckYourDiskDevices");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(std::ptr::null()),
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return;
        }
        let null = std::ptr::null_mut();
        let h = CreateWindowExW(
            0,
            name.as_ptr(),
            name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null,
            null,
            wc.hInstance,
            null,
        );
        if h.is_null() {
            return;
        }
        DEVICES_HWND.store(h, SeqCst);
        if TRAY_STOP.load(SeqCst) {
            DestroyWindow(h);
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null, 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

static TRAY_THREAD: std::sync::OnceLock<thread::Thread> = std::sync::OnceLock::new();
static TRAY_STOP: AtomicBool = AtomicBool::new(false);
static DEVICES_HWND: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
pub(super) fn wake() {
    if let Some(t) = TRAY_THREAD.get() {
        t.unpark()
    }
}
pub fn stop() {
    TRAY_STOP.store(true, SeqCst);
    if let Some(t) = TRAY_THREAD.get() {
        t.unpark()
    }
    let h = DEVICES_HWND.load(SeqCst);
    if !h.is_null() {
        unsafe {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
}
