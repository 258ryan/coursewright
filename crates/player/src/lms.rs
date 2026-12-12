//! What an LMS is told about a learner, and the resume data it keeps.
//!
//! Pure: no browser and no I/O, so the mapping is tested natively. The
//! player's web layer finds the LMS's SCORM API and passes these values to
//! it.
//!
//! # Resume data
//!
//! A [`PlayerState`] is stored in `suspend_data` as `p1.` followed by the
//! state's JSON, deflated and written as unpadded URL-safe base64. The text
//! is plain ASCII with no quotes, so no LMS has to escape it. SCORM 1.2
//! allows only 4096 characters, so when the full state doesn't fit it is
//! trimmed in stages (see [`encode_state`]) rather than cut off, because a
//! cut-off string can't be decoded at all. SCORM 2004 allows 64000.
//!
//! `p1` is the format's version. A later format gets a new prefix, and
//! [`decode_state`] refuses what it doesn't know, so a learner starts over
//! rather than resuming from a misread state.

use std::io::{Read, Write};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;

use scormcraft_core::schema::{LocalizedString, Question, QuestionKind};

use crate::engine::PlayerState;
use crate::grade::{Answer, Grade};

/// Which SCORM data model the LMS speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// SCORM 1.2 (`API`, `cmi.core.*`).
    Scorm12,
    /// SCORM 2004 (`API_1484_11`, `cmi.*`).
    Scorm2004,
}

impl Api {
    /// Characters `cmi.suspend_data` holds.
    pub const fn suspend_limit(self) -> usize {
        match self {
            Api::Scorm12 => 4096,
            Api::Scorm2004 => 64_000,
        }
    }
}

const PREFIX: &str = "p1.";

/// Most a stored state may inflate to. Resume data comes from the LMS, so
/// it is not trusted to be small.
const MAX_INFLATED: u64 = 4 * 1024 * 1024;

/// The state as text for `suspend_data`, within `limit` characters when it
/// can be. When the full state is too long, each stage drops more:
/// 1. what rebuilds itself: block states, classes, layer timing and
///    memory, which triggers fired, which media finished, the visible layers;
/// 2. the back-button history;
/// 3. everything but progress: where the learner is, what they visited,
///    completed and answered, their variables, quiz draws, and the score.
///
/// The last stage is returned even if it is still over the limit.
pub fn encode_state(state: &PlayerState, limit: usize) -> String {
    let mut s = state.clone();
    let mut text = pack(&s);
    for stage in 1..=3 {
        if text.len() <= limit {
            break;
        }
        match stage {
            1 => {
                s.block_states.clear();
                s.classes.clear();
                s.layers.clear();
                s.layer_ms.clear();
                s.layer_memory.clear();
                s.fired_once.clear();
                s.media_done.clear();
            }
            2 => s.history.clear(),
            _ => {
                s = PlayerState {
                    started: true,
                    position: s.position,
                    visited: s.visited,
                    completed_slides: s.completed_slides,
                    variables: s.variables,
                    answers: s.answers,
                    draws: s.draws,
                    retries: s.retries,
                    completed: s.completed,
                    passed: s.passed,
                    total_ms: s.total_ms,
                    rng: s.rng,
                    ..Default::default()
                }
            }
        }
        text = pack(&s);
    }
    text
}

fn pack(state: &PlayerState) -> String {
    // Serializing plain data into memory can't fail.
    let json = serde_json::to_vec(state).unwrap_or_default();
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
    let _ = enc.write_all(&json);
    let packed = enc.finish().unwrap_or_default();
    format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(packed))
}

/// The state [`encode_state`] stored, or `None` for empty, foreign or
/// damaged data.
pub fn decode_state(text: &str) -> Option<PlayerState> {
    let packed = URL_SAFE_NO_PAD.decode(text.trim().strip_prefix(PREFIX)?).ok()?;
    let mut json = Vec::new();
    DeflateDecoder::new(packed.as_slice()).take(MAX_INFLATED).read_to_end(&mut json).ok()?;
    serde_json::from_slice(&json).ok()
}

/// What the learner has achieved, as the player knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress<'a> {
    pub completed: bool,
    /// `None` until the course has a pass/fail result.
    pub passed: Option<bool>,
    /// 0 to 100, if anything is assessed.
    pub score: Option<f64>,
    /// The current slide's id.
    pub location: &'a str,
    /// From [`encode_state`].
    pub suspend_data: &'a str,
    /// How long this launch has run.
    pub session_ms: f64,
}

/// The CMI elements to set for `progress`, in order. All are write-only or
/// settable in both data models; the API's own status elements aren't read.
pub fn cmi_values(api: Api, p: &Progress) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    match api {
        Api::Scorm12 => {
            // 1.2 has one status for completion and success; passing or
            // failing wins over completing.
            let status = match (p.completed, p.passed) {
                (_, Some(true)) => "passed",
                (_, Some(false)) => "failed",
                (true, None) => "completed",
                (false, None) => "incomplete",
            };
            out.push(("cmi.core.lesson_status", status.into()));
            if let Some(score) = p.score {
                out.push(("cmi.core.score.raw", number(score)));
                out.push(("cmi.core.score.min", "0".into()));
                out.push(("cmi.core.score.max", "100".into()));
            }
            out.push(("cmi.core.lesson_location", p.location.into()));
            out.push(("cmi.suspend_data", p.suspend_data.into()));
            out.push(("cmi.core.session_time", session_time(api, p.session_ms)));
            out.push(("cmi.core.exit", if p.completed { "" } else { "suspend" }.into()));
        }
        Api::Scorm2004 => {
            out.push(("cmi.completion_status", if p.completed { "completed" } else { "incomplete" }.into()));
            let success = match p.passed {
                Some(true) => "passed",
                Some(false) => "failed",
                None => "unknown",
            };
            out.push(("cmi.success_status", success.into()));
            if let Some(score) = p.score {
                out.push(("cmi.score.raw", number(score)));
                out.push(("cmi.score.min", "0".into()));
                out.push(("cmi.score.max", "100".into()));
                out.push(("cmi.score.scaled", number_to(score / 100.0, 4)));
            }
            out.push(("cmi.location", p.location.into()));
            out.push(("cmi.suspend_data", p.suspend_data.into()));
            out.push(("cmi.session_time", session_time(api, p.session_ms)));
            out.push(("cmi.exit", if p.completed { "normal" } else { "suspend" }.into()));
        }
    }
    out
}

/// The elements a launch reads to resume: location and suspend data.
pub const fn resume_elements(api: Api) -> (&'static str, &'static str) {
    match api {
        Api::Scorm12 => ("cmi.core.lesson_location", "cmi.suspend_data"),
        Api::Scorm2004 => ("cmi.location", "cmi.suspend_data"),
    }
}

/// The API's calls, by name: initialize, finish, get, set, commit.
pub const fn api_calls(api: Api) -> [&'static str; 5] {
    match api {
        Api::Scorm12 => ["LMSInitialize", "LMSFinish", "LMSGetValue", "LMSSetValue", "LMSCommit"],
        Api::Scorm2004 => ["Initialize", "Terminate", "GetValue", "SetValue", "Commit"],
    }
}

/// The global the LMS provides.
pub const fn api_object(api: Api) -> &'static str {
    match api {
        Api::Scorm12 => "API",
        Api::Scorm2004 => "API_1484_11",
    }
}

/// The most characters SCORM 1.2 keeps in one interaction value.
const SHORT: usize = 255;

/// The CMI elements recording one graded answer as interaction `n` (the
/// LMS's `cmi.interactions._count`), in the order the data model wants them.
///
/// Identifiers are made from the words the learner saw, not internal ids,
/// because the people who read LMS reports have nothing to look an id up in.
/// `timestamp` is ISO 8601 and only 2004 takes it.
pub fn interaction_values(api: Api, n: u32, q: &Question, answer: &Answer, grade: &Grade, text: &dyn Fn(&LocalizedString) -> String, timestamp: &str) -> Vec<(String, String)> {
    let v2004 = api == Api::Scorm2004;
    // Separators between answers, and between the two halves of a match.
    let (and, to) = if v2004 { ("[,]", "[.]") } else { (",", ".") };
    let name = |s: &LocalizedString| slug(&text(s), 60);
    let list = |v: Vec<String>| v.join(and);
    let pair = |a: String, b: String| format!("{a}{to}{b}");
    let (kind, correct, given) = match (&q.kind, answer) {
        (QuestionKind::MultipleChoice { choices, .. }, Answer::Choices(ids)) => (
            "choice",
            list(choices.iter().filter(|c| c.correct).map(|c| name(&c.text)).collect()),
            list(ids.iter().filter_map(|i| choices.iter().find(|c| &c.id == i)).map(|c| name(&c.text)).collect()),
        ),
        (QuestionKind::TrueFalse { correct_answer }, Answer::TrueFalse(b)) => {
            let word = |b: bool| if v2004 { b.to_string() } else { if b { "t" } else { "f" }.to_owned() };
            ("true-false", word(*correct_answer), word(*b))
        }
        (QuestionKind::FillInBlank { accepted_answers, .. }, Answer::Text(t)) => ("fill-in", accepted_answers.first().map(|a| a.value.clone()).unwrap_or_default(), t.clone()),
        (QuestionKind::Matching { pairs }, Answer::Pairs(m)) => {
            let find = |id| pairs.iter().find(|p| &p.id == id);
            (
                "matching",
                list(pairs.iter().map(|p| pair(name(&p.prompt), name(&p.matches))).collect()),
                list(m.iter().filter_map(|(a, b)| Some(pair(name(&find(a)?.prompt), name(&find(b)?.matches)))).collect()),
            )
        }
        (QuestionKind::DragDrop { items, zones }, Answer::Placement(m)) => {
            let zone = |id: &str| zones.iter().find(|z| z.id == id).map(|z| name(&z.label)).unwrap_or_else(|| slug(id, 60));
            (
                "matching",
                list(items.iter().map(|i| pair(name(&i.label), zone(&i.zone))).collect()),
                list(m.iter().filter_map(|(a, b)| Some(pair(name(&items.iter().find(|i| &i.id == a)?.label), zone(b)))).collect()),
            )
        }
        // 2004 takes a range as "min[:]max"; 1.2 only a single number.
        (QuestionKind::Numeric { min, max }, Answer::Text(t)) => {
            let pattern = match (v2004, min == max) {
                (true, _) => format!("{}[:]{}", number_to(*min, 6), number_to(*max, 6)),
                (false, true) => number_to(*min, 6),
                (false, false) => String::new(),
            };
            ("numeric", pattern, t.trim().to_owned())
        }
        (QuestionKind::Sequence { items }, Answer::Choices(ids)) => (
            "sequencing",
            list(items.iter().map(|i| name(&i.label)).collect()),
            list(ids.iter().filter_map(|id| items.iter().find(|i| &i.id == id)).map(|i| name(&i.label)).collect()),
        ),
        // An answer of the wrong shape is never graded.
        _ => return Vec::new(),
    };
    let fit = |s: String| if v2004 { s } else { s.chars().take(SHORT).collect() };
    let prompt = text(&q.base.prompt);
    let short_id: String = q.base.id.as_str().chars().take(8).collect();
    let mut out = Vec::new();
    let mut set = |element: &str, value: String| out.push((format!("cmi.interactions.{n}.{element}"), value));
    set("id", format!("{}_{short_id}", slug(&prompt, 60)));
    set("type", kind.into());
    if v2004 {
        set("timestamp", timestamp.into());
        set("description", plain(&prompt).chars().take(250).collect());
    }
    if !correct.is_empty() {
        set("correct_responses.0.pattern", fit(correct));
    }
    set("weighting", number(grade.possible));
    set(if v2004 { "learner_response" } else { "student_response" }, fit(given));
    set("result", if grade.correct { "correct" } else if v2004 { "incorrect" } else { "wrong" }.into());
    out
}

/// Text without its markup, spaces collapsed.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => {
                tag = false;
                out.push(' ');
            }
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `s` as an identifier an LMS accepts: letters and digits joined by `_`.
fn slug(s: &str, max: usize) -> String {
    let words = plain(s);
    let joined = words.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("_");
    // Text with no ASCII letters at all still needs some identifier.
    if joined.is_empty() { "item".into() } else { joined.chars().take(max).collect() }
}

fn number(n: f64) -> String {
    number_to(n, 2)
}

/// `n` to at most `places` decimals, without trailing zeros.
fn number_to(n: f64, places: usize) -> String {
    // Adding 0.0 turns -0.0 into 0.0, so nothing is ever reported as "-0".
    let s = format!("{:.places$}", n + 0.0);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

/// A session length: `HHHH:MM:SS.SS` for 1.2, an ISO 8601 duration for 2004.
pub fn session_time(api: Api, ms: f64) -> String {
    let cs = (ms.max(0.0) / 10.0).round() as u64;
    let (h, m, s, c) = (cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100);
    match api {
        Api::Scorm12 => format!("{h:04}:{m:02}:{s:02}.{c:02}"),
        Api::Scorm2004 => format!("PT{h}H{m}M{s}.{c:02}S"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::Id;

    fn id(n: u128) -> Id {
        Id::try_from(uuid_str(n)).unwrap()
    }

    fn uuid_str(n: u128) -> String {
        // Spread the bits so the ids look random and don't compress well.
        let x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835) ^ (n << 64);
        let h = format!("{x:032x}");
        format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
    }

    fn state(slides: usize) -> PlayerState {
        let mut s = PlayerState { started: true, position: slides / 2, rng: u64::MAX - 12345, total_ms: 91_234.5, ..Default::default() };
        for n in 0..slides as u128 {
            s.visited.insert(id(n));
            s.completed_slides.insert(id(n));
            s.history.push(n as usize);
            s.block_states.insert(id(1000 + n), "hover".into());
            s.fired_once.insert(id(2000 + n));
        }
        s
    }

    #[test]
    fn state_round_trips_exactly() {
        let s = state(10);
        let text = encode_state(&s, Api::Scorm12.suspend_limit());
        assert!(text.starts_with("p1."));
        assert!(text.is_ascii() && !text.contains(['"', '\\']));
        // Not trimmed, and the full-range rng survives (JavaScript could not hold it as a number).
        assert_eq!(decode_state(&text), Some(s));
    }

    #[test]
    fn big_state_is_trimmed_to_fit_1_2_but_keeps_progress() {
        let s = state(120);
        let full = encode_state(&s, usize::MAX);
        assert!(full.len() > 4096);
        let text = encode_state(&s, Api::Scorm12.suspend_limit());
        assert!(text.len() <= 4096, "{}", text.len());
        let got = decode_state(&text).unwrap();
        assert_eq!(got.position, s.position);
        assert_eq!(got.visited, s.visited);
        assert_eq!(got.completed_slides, s.completed_slides);
        assert_eq!(got.rng, s.rng);
        assert!(got.block_states.is_empty() && got.history.is_empty());
        // 2004 has room for all of it.
        assert_eq!(decode_state(&encode_state(&s, Api::Scorm2004.suspend_limit())), Some(s));
    }

    #[test]
    fn foreign_or_damaged_data_is_refused() {
        for bad in ["", "{}", "p2.AAAA", "p1.", "p1.!!!", "p1.AAAA"] {
            assert_eq!(decode_state(bad), None, "{bad}");
        }
    }

    #[test]
    fn inflated_size_is_capped() {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&vec![b' '; (MAX_INFLATED as usize) * 2]).unwrap();
        let text = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(enc.finish().unwrap()));
        assert_eq!(decode_state(&text), None);
    }

    fn progress(completed: bool, passed: Option<bool>, score: Option<f64>) -> Progress<'static> {
        Progress { completed, passed, score, location: "slide-1", suspend_data: "p1.abc", session_ms: 65_430.0 }
    }

    fn get<'a>(v: &'a [(&'static str, String)], k: &str) -> Option<&'a str> {
        v.iter().find(|(key, _)| *key == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn scorm_12_values() {
        let v = cmi_values(Api::Scorm12, &progress(false, None, None));
        assert_eq!(get(&v, "cmi.core.lesson_status"), Some("incomplete"));
        assert_eq!(get(&v, "cmi.core.score.raw"), None);
        assert_eq!(get(&v, "cmi.core.exit"), Some("suspend"));
        assert_eq!(get(&v, "cmi.core.lesson_location"), Some("slide-1"));
        assert_eq!(get(&v, "cmi.suspend_data"), Some("p1.abc"));
        assert_eq!(get(&v, "cmi.core.session_time"), Some("0000:01:05.43"));

        let v = cmi_values(Api::Scorm12, &progress(true, None, None));
        assert_eq!(get(&v, "cmi.core.lesson_status"), Some("completed"));
        assert_eq!(get(&v, "cmi.core.exit"), Some(""));

        let v = cmi_values(Api::Scorm12, &progress(true, Some(true), Some(86.666)));
        assert_eq!(get(&v, "cmi.core.lesson_status"), Some("passed"));
        assert_eq!(get(&v, "cmi.core.score.raw"), Some("86.67"));
        assert_eq!((get(&v, "cmi.core.score.min"), get(&v, "cmi.core.score.max")), (Some("0"), Some("100")));

        let v = cmi_values(Api::Scorm12, &progress(true, Some(false), Some(40.0)));
        assert_eq!(get(&v, "cmi.core.lesson_status"), Some("failed"));
        assert_eq!(get(&v, "cmi.core.score.raw"), Some("40"));
    }

    #[test]
    fn scorm_2004_values() {
        let v = cmi_values(Api::Scorm2004, &progress(false, None, Some(50.0)));
        assert_eq!(get(&v, "cmi.completion_status"), Some("incomplete"));
        assert_eq!(get(&v, "cmi.success_status"), Some("unknown"));
        assert_eq!(get(&v, "cmi.score.scaled"), Some("0.5"));
        assert_eq!(get(&v, "cmi.exit"), Some("suspend"));
        assert_eq!(get(&v, "cmi.session_time"), Some("PT0H1M5.43S"));

        let v = cmi_values(Api::Scorm2004, &progress(true, Some(true), Some(86.666)));
        assert_eq!(get(&v, "cmi.completion_status"), Some("completed"));
        assert_eq!(get(&v, "cmi.success_status"), Some("passed"));
        assert_eq!(get(&v, "cmi.score.raw"), Some("86.67"));
        assert_eq!(get(&v, "cmi.score.scaled"), Some("0.8667"));
        assert_eq!(get(&v, "cmi.exit"), Some("normal"));

        let v = cmi_values(Api::Scorm2004, &progress(true, Some(false), Some(0.0)));
        assert_eq!(get(&v, "cmi.success_status"), Some("failed"));
        assert_eq!(get(&v, "cmi.score.scaled"), Some("0"));
        let v = cmi_values(Api::Scorm12, &progress(false, None, Some(-0.0)));
        assert_eq!(get(&v, "cmi.core.score.raw"), Some("0"), "never -0");
    }

    #[test]
    fn session_time_formats() {
        assert_eq!(session_time(Api::Scorm12, 0.0), "0000:00:00.00");
        assert_eq!(session_time(Api::Scorm12, 3_723_450.0), "0001:02:03.45");
        assert_eq!(session_time(Api::Scorm2004, 3_723_450.0), "PT1H2M3.45S");
        assert_eq!(session_time(Api::Scorm2004, -5.0), "PT0H0M0.00S");
        assert_eq!(session_time(Api::Scorm2004, f64::NAN), "PT0H0M0.00S");
    }

    #[test]
    fn answers_are_recorded_in_each_versions_format() {
        let q: Question = serde_json::from_value(serde_json::json!({
            "id": uuid_str(1), "type": "multiple-choice", "prompt": { "en": "<p>What do you <b>do</b>?</p>" }, "allowMultiple": true,
            "choices": [{ "id": uuid_str(2), "text": { "en": "Warn people" }, "correct": true }, { "id": uuid_str(3), "text": { "en": "Walk around it." } }] }))
        .unwrap();
        let answer = Answer::Choices(vec![Id::try_from(uuid_str(3)).unwrap(), Id::try_from(uuid_str(2)).unwrap()]);
        let grade = Grade { correct: false, earned: 0.0, possible: 10.0, feedback: None };
        let text = |s: &LocalizedString| s.resolve("en", "en").unwrap_or_default().to_owned();
        let run = |api| interaction_values(api, 3, &q, &answer, &grade, &text, "2026-01-02T03:04:05Z");
        let v = run(Api::Scorm12);
        let at = |v: &[(String, String)], k: &str| v.iter().find(|(e, _)| e == &format!("cmi.interactions.3.{k}")).map(|(_, v)| v.clone());
        assert!(v[0].1.starts_with("What_do_you_do_"), "{}", v[0].1);
        assert_eq!(at(&v, "student_response").as_deref(), Some("Walk_around_it,Warn_people"));
        assert_eq!(at(&v, "correct_responses.0.pattern").as_deref(), Some("Warn_people"));
        assert_eq!(at(&v, "result").as_deref(), Some("wrong"));
        assert_eq!(at(&v, "timestamp"), None);
        let v = run(Api::Scorm2004);
        assert_eq!(at(&v, "learner_response").as_deref(), Some("Walk_around_it[,]Warn_people"));
        assert_eq!(at(&v, "result").as_deref(), Some("incorrect"));
        assert_eq!(at(&v, "description").as_deref(), Some("What do you do ?"));
    }

    #[test]
    fn api_names() {
        assert_eq!(api_object(Api::Scorm12), "API");
        assert_eq!(api_object(Api::Scorm2004), "API_1484_11");
        assert_eq!(api_calls(Api::Scorm12)[0], "LMSInitialize");
        assert_eq!(api_calls(Api::Scorm2004)[1], "Terminate");
        assert_eq!(resume_elements(Api::Scorm12).0, "cmi.core.lesson_location");
    }
}
