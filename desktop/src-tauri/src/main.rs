#![cfg_attr(windows, windows_subsystem = "windows")]

mod bridge;
mod profile_files;

use profile_files::{
    copy_text, export_connection_report, export_profile_file, import_profile_file,
    prepare_profile_for_agent, read_pasted_text,
};

use bridge::NativeBridge;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::Manager;
use tauri::State;

struct Desktop {
    bridge: Option<NativeBridge>,
    page: Mutex<String>,
}

#[derive(Serialize)]
struct Startup {
    mode: &'static str,
    page: String,
}

fn management_page(value: &str) -> bool {
    matches!(value, "servers" | "profiles" | "settings" | "finder")
}

#[tauri::command]
fn startup(state: State<'_, Desktop>) -> Startup {
    Startup {
        mode: if state.bridge.is_some() {
            "native"
        } else {
            "preview"
        },
        page: state.page.lock().unwrap().clone(),
    }
}

impl Desktop {
    fn native(&self) -> Result<&NativeBridge, String> {
        self.bridge
            .as_ref()
            .ok_or_else(|| "Окно предпросмотра работает с тестовыми данными.".into())
    }
}

#[tauri::command]
async fn snapshot(state: State<'_, Desktop>) -> Result<Value, String> {
    state.native()?.request("snapshot", json!({})).await
}

#[tauri::command]
async fn window_ready(
    window: tauri::WebviewWindow,
    state: State<'_, Desktop>,
    dark: bool,
) -> Result<(), String> {
    if !window.is_visible().map_err(|e| e.to_string())? {
        // Match the first frame even if WebView2 hasn't presented it to Windows yet.
        let shade = if dark { 10 } else { 255 };
        let _ = window.set_background_color(Some(tauri::window::Color(shade, shade, shade, 255)));
        window.show().map_err(|e| e.to_string())?;
        let _ = window.set_focus();
        if !window.is_visible().map_err(|e| e.to_string())? {
            return Err("Не удалось показать окно управления.".into());
        }
    }
    if let Some(bridge) = &state.bridge {
        bridge.request("windowReady", json!({})).await?;
    }
    Ok(())
}

#[tauri::command]
async fn finder_options(state: State<'_, Desktop>) -> Result<Value, String> {
    state.native()?.request("finderOptions", json!({})).await
}

#[tauri::command]
async fn probe_proton(state: State<'_, Desktop>, payload: Value) -> Result<Value, String> {
    state.native()?.request("probeProton", payload).await
}

#[tauri::command]
fn open_proton_downloads() -> Result<(), String> {
    webbrowser::open("https://account.protonvpn.com/downloads")
        .map_err(|_| "Не удалось открыть страницу загрузки Proton VPN".to_string())
}

#[tauri::command]
async fn proton_servers() -> Result<Vec<Value>, String> {
    tauri::async_runtime::spawn_blocking(v2dpi_update::proton::servers)
        .await
        .map_err(|_| "Ошибка загрузки каталога Proton VPN".to_owned())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn preview_profile(
    routes: v2dpi_update::routes::Routes,
) -> Result<v2dpi_update::routes::BuiltIn, String> {
    v2dpi_update::catalog::bundled()
        .built_in("", Some(routes))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn profile_document(id: String, state: State<'_, Desktop>) -> Result<String, String> {
    let reply = state
        .native()?
        .request("profileDocument", json!({ "id": id }))
        .await?;
    serde_json::from_value(reply)
        .map_err(|_| "Приложение вернуло некорректный документ профиля.".into())
}

#[tauri::command]
async fn connection_report(state: State<'_, Desktop>) -> Result<String, String> {
    let reply = state
        .native()?
        .request("connectionReport", json!({}))
        .await?;
    serde_json::from_value(reply).map_err(|_| "Не удалось прочитать отчёт.".into())
}

#[tauri::command]
async fn action(payload: Value, state: State<'_, Desktop>) -> Result<Value, String> {
    state.native()?.request("action", payload).await
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let native = args.iter().any(|arg| arg == "--native-bridge");
    let page = args
        .windows(2)
        .find(|pair| pair[0] == "--page" && management_page(&pair[1]))
        .map_or_else(|| "servers".into(), |pair| pair[1].clone());

    let mut context = tauri::generate_context!();
    if cfg!(windows) {
        for window in &mut context.config_mut().app.windows {
            if window.label == "main" {
                window.visible = false;
                window.focus = false;
            }
        }
    }

    let app = tauri::Builder::default()
        .on_window_event(move |window, event| {
            #[cfg(target_os = "macos")]
            if native && window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    if window.hide().is_ok() {
                        api.prevent_close();
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .manage(Desktop {
            bridge: native.then(NativeBridge::new),
            page: Mutex::new(page),
        })
        .setup(move |app| {
            if native {
                NativeBridge::listen(app.handle().clone());
            } else if let Some(window) = app.get_webview_window("main") {
                window.set_title("V2DPI — Предпросмотр")?;
            }
            #[cfg(not(windows))]
            if let Some(window) = app.get_webview_window("main") {
                window.set_focus()?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            window_ready,
            snapshot,
            action,
            profile_document,
            preview_profile,
            open_proton_downloads,
            proton_servers,
            probe_proton,
            finder_options,
            import_profile_file,
            export_profile_file,
            prepare_profile_for_agent,
            profile_files::pick_strategy,
            profile_files::stop_strategy,
            copy_text,
            read_pasted_text,
            connection_report,
            export_connection_report
        ])
        .build(context)
        .expect("Не удалось открыть окно V2DPI");

    // Switching to accessory mode after the window opens can send it behind other apps.
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        if native {
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
        }
        app
    };
    app.run(|_, _| {});
}
