#![cfg_attr(all(not(debug_assertions), feature = "desktop"), windows_subsystem = "windows")]

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use wechat_ai_autoreply::bot;
use wechat_ai_autoreply::http;
use wechat_ai_autoreply::paths;
use wechat_ai_autoreply::service::AppService;

fn pick_free_port(preferred: u16) -> u16 {
    for port in preferred..preferred.saturating_add(50) {
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
        .unwrap_or(preferred)
}

async fn serve_http(svc: Arc<AppService>, port: u16) -> Result<(), String> {
    let app = http::build_router(svc);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("端口 127.0.0.1:{} 监听失败: {}", port, e))?;
    axum::serve(listener, app).await.map_err(|e| e.to_string())
}

fn run_server_cli(svc: Arc<AppService>, port: u16) {
    let rt = tokio::runtime::Runtime::new().expect("创建 Tokio 运行时失败");
    rt.block_on(async move {
        println!("WeChat AI 控制中心已启动: http://127.0.0.1:{}", port);
        let svc_shutdown = svc.clone();
        let server = serve_http(svc, port);
        tokio::select! {
            res = server => {
                if let Err(e) = res {
                    eprintln!("服务异常退出: {}", e);
                }
            }
            _ = tokio::signal::ctrl_c() => {
                svc_shutdown.shutdown();
            }
        }
    });
}

#[cfg(feature = "desktop")]
mod desktop {
    use super::serve_http;
    use std::sync::Arc;
    use wechat_ai_autoreply::service::AppService;

    const SHIM_JS: &str = r#"
(function () {
  function findInvoke() {
    try {
      if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
        return window.__TAURI__.core.invoke;
      }
      if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {
        return function (cmd, args) { return window.__TAURI_INTERNALS__.invoke(cmd, args || {}); };
      }
    } catch (e) {}
    return null;
  }
  function install() {
    var invoke = findInvoke();
    if (!invoke) {
      setTimeout(install, 30);
      return;
    }
    window.pywebview = {
      api: {
        minimize: function () { invoke('window_minimize'); },
        toggle_maximize: function () { invoke('window_toggle_maximize'); },
        close: function () { invoke('window_close'); },
        start_drag: function () { invoke('window_start_drag'); }
      }
    };
  }
  install();
})();
"#;

    #[tauri::command]
    fn window_minimize(window: tauri::WebviewWindow) {
        let _ = window.minimize();
    }

    #[tauri::command]
    fn window_toggle_maximize(window: tauri::WebviewWindow) {
        if window.is_maximized().unwrap_or(false) {
            let _ = window.unmaximize();
        } else {
            let _ = window.maximize();
        }
    }

    #[tauri::command]
    fn window_close(window: tauri::WebviewWindow) {
        let _ = window.close();
    }

    #[tauri::command]
    fn window_start_drag(window: tauri::WebviewWindow) {
        let _ = window.start_dragging();
    }

    pub fn run(svc: Arc<AppService>, port: u16) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("创建 Tokio 运行时失败");
        let server_svc = svc.clone();
        rt.spawn(async move {
            let _ = serve_http(server_svc, port).await;
        });
        let shutdown_svc = svc.clone();
        let builder = tauri::Builder::default()
            .invoke_handler(tauri::generate_handler![
                window_minimize,
                window_toggle_maximize,
                window_close,
                window_start_drag
            ])
            .setup(move |app| {
                let url = format!("http://127.0.0.1:{}", port);
                let _window = tauri::WebviewWindowBuilder::new(
                    app,
                    "main",
                    tauri::WebviewUrl::External(url.parse().map_err(|e| format!("URL 无效: {}", e))?),
                )
                .title("微信 AI 回复助手")
                .inner_size(1200.0, 800.0)
                .min_inner_size(960.0, 620.0)
                .decorations(false)
                .initialization_script(SHIM_JS)
                .build()
                .map_err(|e| format!("创建窗口失败: {}", e))?;
                Ok(())
            })
            .on_window_event(move |_window, event| {
                if let tauri::WindowEvent::Destroyed = event {
                    shutdown_svc.shutdown();
                }
            });
        if let Err(e) = builder.run(tauri::generate_context!()) {
            eprintln!("桌面窗口运行失败: {}", e);
        }
        // Keep the runtime alive for the duration of the Tauri loop.
        drop(rt);
        let _ = svc;
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("wechat-ai-autoreply {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Ok(dir) = std::env::var("WECHAT_AI_WORKSPACE") {
        if !dir.trim().is_empty() {
            paths::init_workspace(PathBuf::from(dir));
        }
    }
    let is_bot = args.iter().any(|a| a == "--bot");
    let is_serve = args.iter().any(|a| a == "--serve");
    let port_arg = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u16>().ok())
        .or_else(|| std::env::var("WEB_PORT").ok().and_then(|s| s.parse::<u16>().ok()));

    if is_bot {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("创建 Tokio 运行时失败");
        rt.block_on(bot::run_bot());
        bot::_cleanup_on_exit();
        return;
    }

    let svc = AppService::new();
    svc.cleanup_previous_processes();
    svc.start_monitors();

    #[cfg(feature = "desktop")]
    {
        if !is_serve {
            let port = port_arg.unwrap_or_else(|| pick_free_port(8765));
            desktop::run(svc, port);
            return;
        }
    }

    let port = port_arg.unwrap_or(8765);
    run_server_cli(svc, port);
}
