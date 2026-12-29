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
pub fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let menu = MenuBuilder::new(app)
        .text("open", "打开 SuckYourDisk")
        .text("scan", "立即扫描")
        .separator()
        .text("exit", "退出")
        .build()?;
    let tray = TrayIconBuilder::with_id("disk")
        .icon(app.default_window_icon().unwrap().clone())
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
            "exit" => a.exit(0),
            _ => (),
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = e
            {
                let _ = popup(tray.app_handle(), position);
            }
        })
        .build(app)?;
    let a = app.handle().clone();
    thread::spawn(move || devices(a));
    let a = app.handle().clone();
    thread::spawn(move || {
        if !a.state::<Shared>().lock().unwrap().demo {
            if let Ok(r) = ReportStore::open().and_then(|db| db.latest()) {
                if volume::current(&r.root)
                    .is_ok_and(|v| v.id == r.volume_id && v.mount_point == r.root)
                {
                    let _ = start_scan_sync(a.clone(), a.state(), r.root);
                }
            }
        }
        let mut last_day = disk_core::store::today();
        loop {
            let day = disk_core::store::today();
            if day != last_day {
                let snapshots = {
                    let state = a.state::<Shared>();
                    let m = state.lock().unwrap();
                    std::iter::once(&*m)
                        .chain(m.parked.values())
                        .filter(|slot| !slot.demo && slot.live == LiveState::Live && !slot.busy())
                        .filter_map(|slot| slot.report.clone())
                        .collect::<Vec<_>>()
                };
                for r in snapshots {
                    if let Ok(v) = volume::current(&r.root) {
                        let _ = ReportStore::open().and_then(|db| db.roll_day(&r, &v));
                    }
                }
                last_day = day;
            }
            let (root, live, demo) = {
                let state = a.state::<Shared>();
                let m = state.lock().unwrap();
                (
                    m.report
                        .as_ref()
                        .map(|r| r.root.clone())
                        .unwrap_or_default(),
                    m.live.clone(),
                    m.demo,
                )
            };
            if let Ok(v) = if demo {
                Ok(DemoData::report().volume)
            } else {
                volume::current(&root)
            } {
                let _ = tray.set_tooltip(Some(format!(
                    "SuckYourDisk · {} {:.1} GiB 可用 · {:?}",
                    v.mount_point,
                    v.free as f64 / 1073741824.,
                    live
                )));
            }
            thread::sleep(std::time::Duration::from_secs(5));
        }
    });
    Ok(())
}
use windows_sys::Win32::{
    Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
};
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_DEVICECHANGE && matches!(w, 0x8000 | 0x8004) {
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
                let present = |m: &Model| {
                    m.report.as_ref().is_none_or(|r| {
                        volumes
                            .iter()
                            .any(|v| v.id == r.volume_id && v.mount_point == r.volume.mount_point)
                    })
                };
                m.parked.retain(|_, p| {
                    if present(p) {
                        true
                    } else {
                        p.cancel.stop();
                        false
                    }
                });
                if !present(&m) && !m.busy() {
                    m.cancel.stop();
                    m.report = None;
                    m.changed();
                    m.publish();
                    m.selected.clear();
                    m.tree = Default::default();
                    m.live = LiveState::Off;
                    drop(m);
                    update(&a)
                }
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
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null, 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}
