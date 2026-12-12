//! The Mac app: the studio in a native window, with the SCORMCraft server
//! inside it (see [`server`]). Built with `--features desktop`.

pub mod assistants;
pub mod bridge;
pub mod private;
pub mod server;
pub mod updates;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;

/// Start the server, then open the studio's window.
pub fn launch(app: fn() -> Element) {
    if let Err(e) = server::start() {
        eprintln!("SCORMCraft couldn't start: {e}");
        std::process::exit(1);
    }
    // Coursewright: no auto-update, it would replace this build with upstream SCORMCraft.
    let _ = updates::start;
    bridge::start_if_enabled();
    let window = WindowBuilder::new().with_title("SCORMCraft Studio").with_inner_size(LogicalSize::new(1440.0, 900.0)).with_min_inner_size(LogicalSize::new(900.0, 600.0));
    let config = Config::new().with_window(window).with_data_directory(server::data_dir().join("webview")).with_disable_context_menu(false).with_custom_head(format!("<script>{}</script>", crate::skin::store::PRELOAD_JS));
    dioxus::LaunchBuilder::desktop().with_cfg(config).launch(app);
}

/// The page helpers the app's Rust calls in its windows (`window.scormcraft`).
const DOM_JS: &str = include_str!("dom.js");

/// Install the page helpers in this window.
pub fn install_dom() {
    scormcraft_platform::run(DOM_JS);
}

/// Give this window's body `class`, as the browser does a pop-out window's.
pub fn set_body_class(class: &str) {
    scormcraft_platform::run(&format!("document.body.className = {};", scormcraft_platform::js_str(class)));
}

/// The window's requests for server files (`/api/...`: pictures, media,
/// fonts) answered by the server inside the app, with the session.
#[component]
pub fn ServerFiles() -> Element {
    use_hook(install_dom);
    dioxus::desktop::use_asset_handler("api", move |request, responder| {
        // A course's embedded HTML runs sandboxed, from no origin at all
        // ("null"); it doesn't get the author's session.
        if request.headers().get("origin").is_some_and(|o| o.as_bytes() == b"null") {
            if let Ok(r) = dioxus::desktop::wry::http::Response::builder().status(403).body(Vec::new()) {
                responder.respond(r);
            }
            return;
        }
        let path = request.uri().path_and_query().map(|p| p.to_string()).unwrap_or_else(|| request.uri().path().to_owned());
        let method = match request.method().as_str() {
            "HEAD" => "HEAD",
            "POST" => "POST",
            "PUT" => "PUT",
            "DELETE" => "DELETE",
            "PATCH" => "PATCH",
            _ => "GET",
        };
        let mut req = crate::http::Req::new(method, path);
        for name in ["range", "content-type", scormcraft_api::CSRF_HEADER] {
            if let Some(v) = request.headers().get(name).and_then(|v| v.to_str().ok()) {
                req = req.header(name, v.to_owned());
            }
        }
        if !request.body().is_empty() {
            req = req.body(request.body().clone());
        }
        spawn(async move {
            let res = match crate::http::send(req).await {
                Ok(r) => r,
                Err(e) => crate::http::Resp { status: 502, headers: vec![], body: e.into_bytes() },
            };
            let mut b = dioxus::desktop::wry::http::Response::builder().status(res.status);
            for (k, v) in &res.headers {
                if matches!(k.as_str(), "content-type" | "content-length" | "content-range" | "accept-ranges" | "cache-control" | "etag" | "last-modified") {
                    b = b.header(k.as_str(), v.as_str());
                }
            }
            if let Ok(r) = b.body(res.body) {
                responder.respond(r);
            }
        });
    });
    rsx! {}
}

/// Testing the Mac app (development builds only): with `SCORMCRAFT_DRIVE_DIR`
/// set, each `<name>.js` dropped in that folder is run in the window as the
/// body of an async function, and what it returns is written to
/// `<name>.out` as JSON (`{"ok": …}` or `{"error": …}`). The end-to-end
/// tests drive the app this way, as Playwright drives the browser.
#[component]
pub fn Drive() -> Element {
    #[cfg(debug_assertions)]
    use_hook(|| {
        let Some(dir) = std::env::var_os("SCORMCRAFT_DRIVE_DIR").map(std::path::PathBuf::from) else { return };
        let _ = std::fs::create_dir_all(&dir);
        spawn(async move {
            loop {
                scormcraft_platform::sleep(100).await;
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                let mut scripts: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect();
                scripts.sort();
                for path in scripts {
                    let Ok(body) = std::fs::read_to_string(&path) else { continue };
                    let _ = std::fs::remove_file(&path);
                    // Start the studio over, as its Reload does.
                    if body.trim() == "scormcraft:reload" {
                        crate::page::reload();
                        let _ = std::fs::write(path.with_extension("out"), r#"{"ok":true}"#);
                        continue;
                    }
                    let out = match document::eval(&body).await {
                        Ok(v) => serde_json::json!({ "ok": v }),
                        Err(e) => serde_json::json!({ "error": e.to_string() }),
                    };
                    let done = path.with_extension("out");
                    let tmp = path.with_extension("tmp");
                    if std::fs::write(&tmp, out.to_string()).is_ok() {
                        let _ = std::fs::rename(&tmp, &done);
                    }
                }
            }
        });
    });
    rsx! {}
}
