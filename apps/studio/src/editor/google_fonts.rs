//! Fonts from Google Fonts. Adding one downloads its files into the course, so
//! the exported course carries them: it works offline and a learner's browser
//! never contacts Google.

use dioxus::prelude::*;

use super::dialog::Dialog;
use super::ui::Ui;
#[cfg(not(target_arch = "wasm32"))]
use super::actions;
use super::Doc;
use crate::i18n::tr;
#[cfg(not(target_arch = "wasm32"))]
use crate::trf;

/// Downloading needs the app: a browser build has no way to fetch the full files.
pub const AVAILABLE: bool = cfg!(not(target_arch = "wasm32"));

#[cfg(any(test, not(target_arch = "wasm32")))]
/// One font file the stylesheet names.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub weight: u16,
    pub italic: bool,
    pub url: String,
}

#[cfg(any(test, not(target_arch = "wasm32")))]
/// The faces in a Google Fonts stylesheet. Only files on Google's own font
/// host are taken.
pub fn parse_css(css: &str) -> Vec<Face> {
    css.split("@font-face")
        .skip(1)
        .filter_map(|block| {
            let value = |name: &str| block.split(name).nth(1)?.split(';').next().map(str::trim);
            let url = block.split("url(").nth(1)?.split(')').next()?.trim_matches(['\'', '"']);
            url.starts_with("https://fonts.gstatic.com/").then(|| Face {
                weight: value("font-weight:").and_then(|w| w.parse().ok()).unwrap_or(400),
                italic: value("font-style:") == Some("italic"),
                url: url.to_owned(),
            })
        })
        .collect()
}

/// A family name as it may go in a request: letters, digits and single spaces.
pub fn clean_family(name: &str) -> String {
    let kept: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(not(target_arch = "wasm32"))]
mod net {
    use super::{clean_family, parse_css, Face};

    /// One connection for every request. An address that doesn't answer (IPv6
    /// with no route, say) is given up on quickly.
    fn agent() -> &'static ureq::Agent {
        static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
        AGENT.get_or_init(|| {
            use std::time::Duration;
            ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(8))).timeout_global(Some(Duration::from_secs(60))).build().into()
        })
    }

    fn get(url: &str) -> Result<Vec<u8>, String> {
        let agent = agent();
        // A plain client name gets whole TrueType files rather than a browser's
        // per-alphabet pieces.
        let mut res = agent.get(url).header("user-agent", "Coursewright").call().map_err(|e| e.to_string())?;
        res.body_mut().with_config().limit(32 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())
    }

    /// Run blocking work off the interface's thread.
    async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let (tx, rx) = futures_channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        rx.await.map_err(|_| "the download stopped".to_owned())?
    }

    /// Every family Google offers, most popular first, with whether it has serifs.
    pub async fn families() -> Result<Vec<(String, bool)>, String> {
        off_thread(|| {
            let bytes = get("https://fonts.google.com/metadata/fonts")?;
            let data: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            let mut list: Vec<(u64, String, bool)> = data["familyMetadataList"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| Some((f["popularity"].as_u64().unwrap_or(u64::MAX), f["family"].as_str()?.to_owned(), f["category"].as_str() == Some("Serif"))))
                .collect();
            list.sort();
            Ok(list.into_iter().map(|(_, name, serif)| (name, serif)).collect())
        })
        .await
    }

    /// The regular, bold and italic files of `family`, as many as it has.
    pub async fn download(family: String) -> Result<Vec<(Face, Vec<u8>)>, String> {
        off_thread(move || {
            let name = clean_family(&family).replace(' ', "+");
            // A family without italics or a bold refuses the fuller request.
            let css = [":ital,wght@0,400;0,700;1,400;1,700", ":wght@400;700", ""]
                .iter()
                .find_map(|axes| get(&format!("https://fonts.googleapis.com/css2?family={name}{axes}")).ok())
                .ok_or_else(|| "Google Fonts has no font by that name, or it could not be reached".to_owned())?;
            let faces = parse_css(&String::from_utf8_lossy(&css));
            if faces.is_empty() {
                return Err("Google Fonts sent no font files".to_owned());
            }
            faces.into_iter().map(|f| get(&f.url).map(|bytes| (f, bytes))).collect()
        })
        .await
    }
}

/// Download `family`, keep its files with the course and use it for the
/// selected text.
#[cfg(not(target_arch = "wasm32"))]
async fn add(doc: Doc, family: String, serif: bool) -> Result<(), String> {
    use scormcraft_core::schema::{FontEntry, FontRegistry};
    use scormcraft_core::Id;

    let files = net::download(family.clone()).await?;
    let tenant = doc.tenant.peek().clone();
    let slug: String = family.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(60).collect();
    let mut added = FontRegistry::new();
    for (face, bytes) in files {
        let suffix = if face.italic { "-italic" } else { "" };
        let file = format!("{slug}-{}{suffix}.ttf", face.weight);
        let asset = crate::api::upload_asset(&tenant, &file, "font/ttf", bytes).await.map_err(|e| e.describe())?;
        let entry: FontEntry = serde_json::from_value(serde_json::json!({
            "id": Id::new(),
            "family": family,
            "source": "uploaded",
            "weights": [face.weight.to_string()],
            "italic": face.italic,
            "googleFamily": family,
            "url": asset.path.to_string(),
            "fallback": if serif { "serif" } else { "sans-serif" },
        }))
        .map_err(|e| e.to_string())?;
        let key = format!("{slug}-{}{suffix}", face.weight).try_into().map_err(|_| "bad font name".to_owned())?;
        added.insert(key, entry);
    }
    let mut fonts = doc.course.peek().fonts.clone();
    fonts.retain(|_, f| f.family != family);
    fonts.extend(added);
    doc.edit(scormcraft_edit::Op::SetFonts { fonts }, None);
    actions::patch_selected_once(doc, "style.fontFamily", move |b| {
        if let Some(s) = actions::text_style_mut(b) {
            s.font_family = family.clone();
        }
    });
    Ok(())
}

/// Pick a Google font by name.
#[component]
pub fn GoogleFontsDialog() -> Element {
    let doc = use_context::<Doc>();
    let mut ui = use_context::<Ui>();
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    #[cfg(not(target_arch = "wasm32"))]
    let list = use_resource(|| async { net::families().await.unwrap_or_default() });
    #[cfg(not(target_arch = "wasm32"))]
    let families: Vec<(String, bool)> = list.read().clone().unwrap_or_default();
    #[cfg(target_arch = "wasm32")]
    let families: Vec<(String, bool)> = Vec::new();

    let known = families.clone();
    let submit = move |_| {
        let typed = clean_family(&name.peek());
        if typed.is_empty() || busy() {
            return;
        }
        // Google's own spelling and kind, when the list knows the font.
        let (family, serif) = known.iter().find(|(f, _)| f.eq_ignore_ascii_case(&typed)).cloned().unwrap_or((typed, false));
        busy.set(true);
        error.set(None);
        #[cfg(not(target_arch = "wasm32"))]
        spawn(async move {
            match add(doc, family, serif).await {
                Ok(()) => ui.google_fonts.set(false),
                Err(e) => {
                    error.set(Some(trf!("Could not add the font: {error}", error = e)));
                    busy.set(false);
                }
            }
        });
        // The font box doesn't offer this in a browser.
        #[cfg(target_arch = "wasm32")]
        let _ = (family, serif, doc);
    };

    rsx! {
        Dialog { title: tr("Add a Google font"), on_close: move |_| ui.google_fonts.set(false),
            form { onsubmit: move |e: FormEvent| e.prevent_default(),
                label { class: "studio-field",
                    span { {tr("Font name")} }
                    input {
                        r#type: "text",
                        list: "google-font-names",
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                    }
                }
                datalist { id: "google-font-names",
                    for (family, _) in families.iter() {
                        option { key: "{family}", value: "{family}" }
                    }
                }
                p { class: "studio-muted", {tr("The font is saved with the course, so learners don't need it installed. Needs an internet connection now.")} }
                if let Some(e) = error() {
                    p { class: "studio-error", role: "alert", "{e}" }
                }
                div { class: "studio-row",
                    button { r#type: "submit", class: "studio-button", disabled: busy() || clean_family(&name()).is_empty(), onclick: submit,
                        if busy() { {tr("Downloading…")} } else { {tr("Add font")} }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stylesheet_gives_its_faces_from_googles_host_only() {
        let css = "@font-face {\n font-family: 'Lora';\n font-style: italic;\n font-weight: 700;\n src: url(https://fonts.gstatic.com/s/lora/a.ttf) format('truetype');\n}\n\
                   @font-face { font-style: normal; font-weight: 400; src: url(https://example.com/x.ttf); }";
        assert_eq!(parse_css(css), [Face { weight: 700, italic: true, url: "https://fonts.gstatic.com/s/lora/a.ttf".into() }]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "needs the internet"]
    fn a_font_downloads_from_google() {
        let list = futures_executor(net::families()).unwrap();
        assert!(list.len() > 1000 && list.iter().any(|(f, serif)| f == "Lora" && *serif), "{}", list.len());
        for family in ["Lora", "Pacifico"] {
            let files = futures_executor(net::download(family.into())).unwrap();
            println!("{family}: {:?}", files.iter().map(|(f, b)| (f.weight, f.italic, b.len())).collect::<Vec<_>>());
            assert!(files.iter().all(|(_, b)| b.starts_with(&[0, 1, 0, 0])), "TrueType");
        }
        assert!(futures_executor(net::download("No Such Font Zzz".into())).is_err());
    }

    /// Wait for a future whose work runs on another thread.
    #[cfg(not(target_arch = "wasm32"))]
    fn futures_executor<T>(f: impl std::future::Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[test]
    fn family_names_are_plain_words() {
        assert_eq!(clean_family("  Open   Sans "), "Open Sans");
        assert_eq!(clean_family("Lora&text=x/../"), "Loratextx");
    }
}
