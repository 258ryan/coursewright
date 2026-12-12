//! The Mac app's side of what the renderer asks of the page: the window
//! does it, through script (the browser build uses web-sys).

/// The video and audio elements of media blocks, by DOM id.
pub mod media {
    use scormcraft_platform::{eval, js_str, run};

    use crate::components::video::Line;

    fn el(id: &str) -> String {
        format!("document.getElementById({})", js_str(id))
    }

    pub async fn current_time(id: &str) -> f64 {
        eval(&format!("const m = {}; return m ? m.currentTime : 0;", el(id))).await.unwrap_or(0.0)
    }

    pub async fn duration(id: &str) -> f64 {
        eval::<f64>(&format!("const m = {}; return m && isFinite(m.duration) ? m.duration : 0;", el(id))).await.unwrap_or(0.0)
    }

    pub fn toggle_play(id: &str) {
        run(&format!("const m = {}; if (m) {{ if (m.paused) m.play().catch(() => {{}}); else m.pause(); }}", el(id)));
    }

    pub fn pause(id: &str) {
        run(&format!("const m = {}; if (m) m.pause();", el(id)));
    }

    pub fn set_rate(id: &str, rate: f64) {
        run(&format!("const m = {}; if (m) m.playbackRate = {rate};", el(id)));
    }

    pub fn seek(id: &str, sec: f64) {
        run(&format!("const m = {}; if (m) m.currentTime = {sec};", el(id)));
    }

    /// Switch every caption track to hidden, which loads its cues.
    pub fn load_cues(id: &str) {
        run(&format!("const m = {}; if (m) for (const t of m.textTracks) if (t.mode === 'disabled') t.mode = 'hidden';", el(id)));
    }

    /// The cues of the first track that has any.
    pub async fn read_cues(id: &str) -> Vec<Line> {
        let raw: Vec<(f64, String)> = eval(&format!(
            "const m = {}; if (!m) return []; for (const t of m.textTracks) {{ if (t.cues && t.cues.length) return [...t.cues].map(c => [c.startTime, c.text || '']); }} return [];",
            el(id)
        ))
        .await
        .unwrap_or_default();
        raw.into_iter()
            .map(|(at, text)| (at, text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")))
            .filter(|(_, t)| !t.is_empty())
            .map(|(at, text)| Line { at, text })
            .collect()
    }
}

/// Blocks on the stage, for dragging one onto another.
pub mod blocks {
    use scormcraft_core::Id;
    use scormcraft_platform::{eval, js_str, run};

    /// A block's width on screen, in client px.
    pub async fn rendered_width(id: &Id) -> Option<f64> {
        eval::<Option<f64>>(&format!("const el = document.querySelector({}); return el ? el.getBoundingClientRect().width : null;", js_str(&format!("[data-id=\"{id}\"]")))).await.flatten()
    }

    pub fn capture_pointer(id: &Id, pointer: i32) {
        run(&format!("const el = document.querySelector({}); if (el) try {{ el.setPointerCapture({pointer}); }} catch (_) {{}}", js_str(&format!("[data-id=\"{id}\"]"))));
    }

    /// The block under a point on screen.
    pub async fn block_at(x: f64, y: f64) -> Option<Id> {
        let found: Option<String> =
            eval::<Option<String>>(&format!("const hit = document.elementFromPoint({x}, {y}); const b = hit && hit.closest('[data-id]'); return b ? b.getAttribute('data-id') : null;")).await.flatten();
        Id::try_from(found?).ok()
    }
}
