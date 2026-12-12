//! Builders for the SCORMCraft course pieces the converters produce.
//!
//! Courses are assembled as JSON and decoded by `scormcraft-core`, so every
//! import goes through the same parsing and validation as a hand-edited
//! file. Blocks and questions are built as typed values first, which keeps
//! their shapes checked by the compiler.

use std::collections::BTreeMap;

use scormcraft_core::schema::{
    AcceptedAnswer, AnswerChoice, Block, BlockKind, ImageBlockFit, Localized, MatchPair, Position, Question, QuestionBase,
    QuestionFeedback, QuestionKind, Size, TextAlign,
};
use scormcraft_core::{Id, LocaleKey, MediaSrc};
use serde_json::{json, Value};

pub const STAGE_W: f64 = 1280.0;
pub const STAGE_H: f64 = 720.0;
pub const MARGIN: f64 = 80.0;
pub const CONTENT_W: f64 = STAGE_W - 2.0 * MARGIN;
/// Where the title block sits and how tall it is.
pub const TITLE_Y: f64 = 48.0;
pub const TITLE_H: f64 = 90.0;
/// First y available to body content below a title.
pub const BODY_Y: f64 = 160.0;
/// Content must end above this y.
pub const BODY_END: f64 = STAGE_H - 40.0;

const TITLE_FONT: f64 = 40.0;
pub const BODY_FONT: f64 = 22.0;

pub fn new_id(prefix: &str) -> String {
    Id::with_prefix(prefix).to_string()
}

/// A valid locale key for `raw` (`en_US` becomes `en-US`), or `en`.
pub fn locale_or_en(raw: &str) -> String {
    let fixed = raw.trim().replace('_', "-");
    LocaleKey::try_from(fixed.as_str()).map(|_| fixed).unwrap_or_else(|_| "en".into())
}

/// A localized string with one entry. `locale` must come from [`locale_or_en`].
pub fn loc<const MAX: usize>(locale: &str, text: impl Into<String>) -> Localized<MAX> {
    let map = LocaleKey::try_from(locale).map(|k| BTreeMap::from([(k, text.into())])).unwrap_or_default();
    Localized(map)
}

/// Truncate to at most `max` characters.
pub fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

fn at(x: f64, y: f64, w: f64, h: f64) -> (Position, Size) {
    (Position { x, y }, Size { width: w, height: h })
}

fn text_block(locale: &str, html: &str, font: f64, bold: bool, (pos, size): (Position, Size)) -> Block {
    let kind = BlockKind::Text { content: loc(locale, html), style: Default::default() };
    let mut b = Block::new(pos, size, kind);
    if let BlockKind::Text { style, .. } = &mut b.kind {
        style.font_size = font;
        style.color = scormcraft_core::Color::hex("#333333");
        if bold {
            style.font_weight = scormcraft_core::schema::FontWeight::W700;
        }
    }
    b
}

/// A slide title: a bold paragraph, as the editor's own layouts do.
pub fn title_block(locale: &str, title: &str) -> Block {
    let html = format!("<p>{}</p>", escape(&clip(title, 300)));
    text_block(locale, &html, TITLE_FONT, true, at(MARGIN, TITLE_Y, CONTENT_W, TITLE_H))
}

/// Body text of the given height at `y`. `html` must already be sanitised.
pub fn body_block(locale: &str, html: &str, y: f64, h: f64) -> Block {
    text_block(locale, html, BODY_FONT, false, at(MARGIN, y, CONTENT_W, h))
}

/// A centred title for a slide that is only a heading.
pub fn centered(mut b: Block) -> Block {
    if let BlockKind::Text { style, .. } = &mut b.kind {
        style.text_align = TextAlign::Center;
    }
    b
}

pub fn image_block(locale: &str, src: &str, alt: &str, y: f64, w: f64, h: f64) -> Option<Block> {
    let src = MediaSrc::try_from(src).ok()?;
    let kind = BlockKind::Image { src, alt: loc(locale, clip(alt, 1000)), fit: ImageBlockFit::Contain, filter: None, crop: None };
    Some(Block::new(Position { x: ((STAGE_W - w) / 2.0).round(), y }, Size { width: w, height: h }, kind))
}

pub enum MediaKind {
    Video,
    Audio,
}

pub fn media_block(kind: MediaKind, src: &str, y: f64, w: f64, h: f64) -> Option<Block> {
    let src = MediaSrc::try_from(src).ok()?;
    let kind = match kind {
        MediaKind::Video => BlockKind::Video { src, provider: Default::default(), autoplay: false, captions: None, chapters: Vec::new(), trim_start_ms: None, trim_end_ms: None },
        MediaKind::Audio => BlockKind::Audio { src, autoplay: false, voiceover: None, captions: None, show_on_canvas: Some(true) },
    };
    Some(Block::new(Position { x: ((STAGE_W - w) / 2.0).round(), y }, Size { width: w, height: h }, kind))
}

/// A full-width sandboxed HTML embed.
pub fn embed_block(html: &str, y: f64, h: f64) -> Block {
    Block::new(Position { x: 0.0, y }, Size { width: STAGE_W, height: h }, BlockKind::Embed { html: html.to_owned() })
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

// ---------------------------------------------------------------------------
// Slides, scenes, course
// ---------------------------------------------------------------------------

pub fn content_slide(name: &str, blocks: &[Block], notes: Option<String>) -> Value {
    let mut s = json!({ "id": new_id("slide"), "name": slide_name(name), "type": "content", "blocks": blocks });
    if let Some(n) = notes.filter(|n| !n.is_empty()) {
        s["notes"] = json!(clip(&n, 5000));
    }
    s
}

pub fn quiz_slide(name: &str, question: &Question) -> Value {
    json!({ "id": new_id("slide"), "name": slide_name(name), "type": "quiz", "question": question })
}

#[allow(dead_code)] // for quiz pools; QTI tests are not drawn from a pool yet
pub fn pool_slide(name: &str, pool_id: &str) -> Value {
    json!({ "id": new_id("slide"), "name": slide_name(name), "type": "quiz-pool", "poolId": pool_id })
}

pub fn slide_name(name: &str) -> String {
    let n = clip(name.trim(), 255);
    if n.is_empty() {
        "Untitled slide".into()
    } else {
        n
    }
}

pub fn scene(name: &str, slides: Vec<Value>) -> Value {
    json!({ "id": new_id("scene"), "name": slide_name(name), "slides": slides })
}

#[allow(dead_code)] // for quiz pools; QTI tests are not drawn from a pool yet
pub fn pool(name: &str, questions: Vec<Question>) -> (String, Value) {
    let id = Id::new().to_string();
    let draw = questions.len();
    (id.clone(), json!({ "id": id, "name": slide_name(name), "questions": questions, "drawCount": draw }))
}

/// Everything a finished conversion hands to [`course`].
pub struct Draft {
    pub title: String,
    pub description: Option<String>,
    pub locale: String,
    pub scenes: Vec<Value>,
    pub pools: Vec<Value>,
    /// Pass threshold, 0..=100.
    pub pass_percent: Option<f64>,
    pub has_quiz: bool,
}

pub fn course(d: Draft) -> Value {
    let title = if d.title.trim().is_empty() { "Imported SCORM course".to_owned() } else { clip(d.title.trim(), 1000) };
    let mut c = json!({
        "id": Id::new().to_string(),
        "metadata": {
            "title": { (d.locale.clone()): title },
            "language": d.locale,
            "supportedLocales": [d.locale],
        },
        "scenes": d.scenes,
        "questionPools": d.pools,
    });
    if let Some(desc) = d.description.filter(|t| !t.trim().is_empty()) {
        c["metadata"]["description"] = json!({ (d.locale.clone()): clip(desc.trim(), 5000) });
    }
    if let Some(p) = d.pass_percent {
        c["scoring"] = json!({ "passingScore": p.clamp(0.0, 100.0) });
        if d.has_quiz {
            c["completion"] = json!({
                "courseRules": [{ "type": "allSlides" }, { "type": "scoreAtLeast", "minimum": p.clamp(0.0, 100.0) }],
                "logicOperator": "all",
            });
        }
    }
    c
}

// ---------------------------------------------------------------------------
// Questions
// ---------------------------------------------------------------------------

/// Settings shared by every question built here.
pub struct Stem<'a> {
    pub locale: &'a str,
    pub prompt: &'a str,
    pub correct_feedback: Option<String>,
    pub incorrect_feedback: Option<String>,
}

fn base(s: &Stem) -> QuestionBase {
    let feedback = (s.correct_feedback.is_some() || s.incorrect_feedback.is_some()).then(|| QuestionFeedback {
        correct: s.correct_feedback.as_deref().map(|t| loc(s.locale, clip(t, 5000))),
        incorrect: s.incorrect_feedback.as_deref().map(|t| loc(s.locale, clip(t, 5000))),
    });
    QuestionBase {
        id: Id::new(),
        prompt: loc(s.locale, clip(s.prompt, 10_000)),
        points: 10.0,
        max_attempts: None,
        incorrect_points: 0.0,
        feedback,
        remediation: None,
        placement: None,
    }
}

/// A choice: text, whether it is correct, optional feedback.
pub struct Choice {
    pub text: String,
    pub correct: bool,
    pub feedback: Option<String>,
}

pub fn multiple_choice(s: &Stem, choices: Vec<Choice>, allow_multiple: bool) -> Question {
    let choices = choices
        .into_iter()
        .map(|c| AnswerChoice {
            id: Id::with_prefix("opt"),
            text: loc(s.locale, clip(&c.text, 2000)),
            correct: c.correct,
            feedback: c.feedback.map(|f| loc(s.locale, clip(&f, 5000))),
        })
        .collect();
    Question { base: base(s), kind: QuestionKind::MultipleChoice { choices, allow_multiple } }
}

pub fn true_false(s: &Stem, correct_answer: bool) -> Question {
    Question { base: base(s), kind: QuestionKind::TrueFalse { correct_answer } }
}

pub fn fill_in_blank(s: &Stem, answers: &[String], case_sensitive: bool) -> Question {
    let accepted_answers = answers.iter().map(|a| AcceptedAnswer { value: clip(a, 255), feedback: None }).collect();
    Question { base: base(s), kind: QuestionKind::FillInBlank { accepted_answers, case_sensitive } }
}

pub fn matching(s: &Stem, pairs: &[(String, String)]) -> Question {
    let pairs = pairs
        .iter()
        .map(|(p, m)| MatchPair {
            id: Id::with_prefix("pair"),
            prompt: loc(s.locale, clip(p, 2000)),
            matches: loc(s.locale, clip(m, 2000)),
            feedback: None,
        })
        .collect();
    Question { base: base(s), kind: QuestionKind::Matching { pairs } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::schema::Course;

    fn stem() -> Stem<'static> {
        Stem { locale: "en", prompt: "Pick one", correct_feedback: Some("Yes".into()), incorrect_feedback: None }
    }

    #[test]
    fn builds_a_valid_course_of_every_slide_kind() {
        let choice = |t: &str, c| Choice { text: t.into(), correct: c, feedback: None };
        let mc = multiple_choice(&stem(), vec![choice("a", true), choice("b", false)], false);
        let in_pool = multiple_choice(&stem(), vec![choice("a", true), choice("b", false)], true);
        let (pool_id, pool) = pool("Exam", vec![in_pool, true_false(&stem(), true)]);
        let blocks = [
            title_block("en", "Hello <b>"),
            body_block("en", "<p>Body</p>", BODY_Y, 200.0),
            embed_block("<p>x</p>", 400.0, 200.0),
        ];
        let scene = scene(
            "Intro",
            vec![
                content_slide("Welcome", &blocks, Some("note".into())),
                quiz_slide("Q1", &mc),
                quiz_slide("Q2", &fill_in_blank(&stem(), &["x".into()], false)),
                quiz_slide("Q3", &matching(&stem(), &[("a".into(), "1".into()), ("b".into(), "2".into())])),
                pool_slide("Exam", &pool_id),
            ],
        );
        let v = course(Draft {
            title: "T".into(),
            description: Some("D".into()),
            locale: locale_or_en("en_US"),
            scenes: vec![scene],
            pools: vec![pool],
            pass_percent: Some(80.0),
            has_quiz: true,
        });
        let c = Course::from_value(v).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.metadata.language.as_str(), "en-US");
        assert_eq!(c.scoring.passing_score, 80.0);
        assert!(c.completion.is_some());
    }

    #[test]
    fn locale_fallback() {
        assert_eq!(locale_or_en("fr_CA"), "fr-CA");
        assert_eq!(locale_or_en("<bad>"), "en");
        assert_eq!(locale_or_en(""), "en");
    }

    #[test]
    fn image_src_must_be_safe() {
        assert!(image_block("en", "scorm-import/1/a.png", "", 0.0, 10.0, 10.0).is_some());
        assert!(image_block("en", "javascript:alert(1)", "", 0.0, 10.0, 10.0).is_none());
    }
}
