//! Properties shown when nothing is selected: the current slide, its
//! question if it is a quiz slide, and the course settings.

use dioxus::prelude::*;
use scormcraft_core::schema::{SequenceItem, AcceptedAnswer, AnswerChoice, Background, DragItem, DropZone, MatchPair, Localized, NavigationMode, Question, QuestionKind, Remediation, ScoringMode, Slide, SlideKind};
use scormcraft_core::{Color, Id};
use scormcraft_edit::Op;

use super::super::Doc;
use super::fields::{set_text, Check, ColorField, NumberField, TextField};
use crate::i18n::{mark, tr};
use crate::trf;

/// Replace the slide with `f` applied to its current version. `field` names
/// the property edited, by its course-JSON name; consecutive edits to the
/// same slide and field merge into one undo step.
fn patch_slide(doc: Doc, slide: &Slide, field: &str, f: impl FnOnce(&mut Slide)) {
    let Some(current) = doc.course.peek().find_slide(slide.id()).cloned() else { return };
    let mut s = current.clone();
    f(&mut s);
    if s != current {
        doc.edit(Op::ReplaceSlide { slide: s }, Some(&format!("{}:{field}", slide.id())));
    }
}

/// Patch the question of a quiz slide.
fn patch_question(doc: Doc, slide: &Slide, field: &str, f: impl FnOnce(&mut Question)) {
    patch_slide(doc, slide, field, |x| {
        if let SlideKind::Quiz { question } = &mut x.kind {
            f(question)
        }
    })
}

/// An `on_change` handler that patches `slide`'s question with `set`.
fn question_setter<T: 'static>(doc: Doc, slide: &Slide, field: &'static str, set: impl Fn(&mut Question, T) + 'static) -> impl FnMut(T) + 'static {
    let slide = slide.clone();
    move |v: T| patch_question(doc, &slide, field, |q| set(q, v))
}

#[component]
pub(super) fn SlidePanel(slide: Slide) -> Element {
    let doc = use_context::<Doc>();
    let done = move |_| doc.seal();
    let locale = doc.course.read().metadata.language.to_string();
    rsx! {
        if let SlideKind::Quiz { question } = &slide.kind {
            QuestionPanel { slide: slide.clone(), question_kind: question.kind.clone(), prompt: question.base.prompt.get(&locale).unwrap_or_default().to_owned(), points: question.base.points, locale: locale.clone() }
        }
        h2 { class: "studio-panel-title", {tr("Slide")} }
        section { class: "studio-section",
            TextField {
                label: tr("Name"),
                value: slide.base.name.clone(),
                on_change: { let s = slide.clone(); move |v: String| if !v.trim().is_empty() { patch_slide(doc, &s, "name", |x| x.base.name = v.trim().to_owned()) } },
                on_done: done,
            }
            TextField {
                label: tr("Notes"),
                value: slide.base.notes.clone().unwrap_or_default(),
                multiline: true,
                on_change: { let s = slide.clone(); move |v: String| patch_slide(doc, &s, "notes", |x| x.base.notes = (!v.is_empty()).then_some(v)) },
                on_done: done,
            }
            ColorField {
                label: tr("Background"),
                value: slide.base.background.as_ref().and_then(|b| b.color.clone()),
                on_change: { let s = slide.clone(); move |c: Option<Color>| patch_slide(doc, &s, "background.color", |x| x.base.background.get_or_insert_with(Background::default).color = c) },
                on_done: done,
            }
            Check {
                label: tr("Show in menu"),
                value: slide.base.show_in_menu,
                on_change: { let s = slide.clone(); move |v| patch_slide(doc, &s, "showInMenu", |x| x.base.show_in_menu = v) },
            }
        }
        if let SlideKind::QuizPool { pool_id } = &slide.kind {
            super::super::pools::PoolPanel { slide: slide.clone(), pool_id: pool_id.clone() }
        }
    }
}

/// Question points bound, as `scormcraft-core` validates it.
const MAX_POINTS: f64 = 10_000.0;

#[component]
fn QuestionPanel(slide: Slide, question_kind: QuestionKind, prompt: String, points: f64, locale: String) -> Element {
    let doc = use_context::<Doc>();
    let done = move |_| doc.seal();
    let loc = locale.clone();
    let remediation = match &slide.kind {
        SlideKind::Quiz { question } => question.base.remediation.as_ref().map(|r| r.slide_id.clone()),
        _ => None,
    };
    let others: Vec<(Id, String)> =
        doc.course.read().slides().filter(|s| s.id() != slide.id()).map(|s| (s.id().clone(), s.base.name.clone())).collect();
    rsx! {
        section { class: "studio-section",
            h3 { {tr("Question")} }
            TextField {
                label: tr("Prompt"),
                value: prompt,
                multiline: true,
                on_change: question_setter(doc, &slide, "question.prompt", move |q, v: String| set_text(&mut q.base.prompt, &loc, v)),
                on_done: done,
            }
            match question_kind {
                QuestionKind::MultipleChoice { choices, allow_multiple } => rsx! {
                    ChoicesEditor { slide: slide.clone(), choices, allow_multiple, locale }
                },
                QuestionKind::TrueFalse { correct_answer } => rsx! {
                    Check {
                        label: tr("The answer is true"),
                        value: correct_answer,
                        on_change: question_setter(doc, &slide, "question.correctAnswer", |q, v: bool| if let QuestionKind::TrueFalse { correct_answer } = &mut q.kind { *correct_answer = v }),
                    }
                },
                QuestionKind::Matching { pairs } => rsx! {
                    PairsEditor { slide: slide.clone(), pairs, locale }
                },
                QuestionKind::FillInBlank { accepted_answers, case_sensitive } => rsx! {
                    AnswersEditor { slide: slide.clone(), answers: accepted_answers, case_sensitive }
                },
                QuestionKind::DragDrop { items, zones } => rsx! {
                    DragDropEditor { slide: slide.clone(), items, zones, locale }
                },
                QuestionKind::Numeric { min, max } => rsx! {
                    NumberRange { slide: slide.clone(), min, max }
                },
                QuestionKind::Sequence { items } => rsx! {
                    SequenceEditor { slide: slide.clone(), items, locale }
                },
            }
            NumberField {
                label: tr("Points"),
                value: points,
                on_change: question_setter(doc, &slide, "question.points", |q, v: f64| q.base.points = v.clamp(0.0, MAX_POINTS)),
                on_done: done,
            }
            label { class: "studio-field wide",
                span { {tr("Review slide when wrong")} }
                select {
                    title: tr("A learner who answers wrong can go to this slide from the feedback; the course's navigation rules don't stop it"),
                    onchange: question_setter(doc, &slide, "question.remediation", |q, e: FormEvent| {
                        q.base.remediation = Id::try_from(e.value()).ok().map(|slide_id| Remediation { slide_id });
                    }),
                    option { value: "", selected: remediation.is_none(), {tr("None")} }
                    for (id, name) in others {
                        option { key: "{id}", value: "{id}", selected: remediation.as_ref() == Some(&id), "{name}" }
                    }
                }
            }
        }
    }
}

fn choices_of(q: &mut Question) -> Option<&mut Vec<AnswerChoice>> {
    match &mut q.kind {
        QuestionKind::MultipleChoice { choices, .. } => Some(choices),
        _ => None,
    }
}

/// Multiple-choice answers bounds, as `scormcraft-core` validates them.
const MIN_CHOICES: usize = 2;
const MAX_CHOICES: usize = 50;

/// A multiple-choice question's answers: mark correct ones, edit, add and
/// remove them.
///
/// Toggling "correct", adding and removing each share one undo key across
/// all choices, so consecutive clicks of one kind undo together; only text
/// edits are keyed per choice.
#[component]
fn ChoicesEditor(slide: Slide, choices: Vec<AnswerChoice>, allow_multiple: bool, locale: String) -> Element {
    let doc = use_context::<Doc>();
    rsx! {
        Check {
            label: tr("Allow more than one answer"),
            value: allow_multiple,
            on_change: question_setter(doc, &slide, "question.allowMultiple", |q, v: bool| if let QuestionKind::MultipleChoice { allow_multiple, .. } = &mut q.kind { *allow_multiple = v }),
        }
        ol { class: "studio-choices",
            for (i, c) in choices.iter().enumerate() {
                li { key: "{c.id}",
                    input {
                        r#type: "checkbox",
                        "aria-label": tr("Correct"),
                        checked: c.correct,
                        onchange: question_setter(doc, &slide, "question.choices.correct", move |q, e: FormEvent| if let Some(cs) = choices_of(q) { cs[i].correct = e.checked() }),
                    }
                    input {
                        r#type: "text",
                        "aria-label": trf!("Choice {n}", n = i + 1),
                        value: "{c.text.get(&locale).unwrap_or_default()}",
                        oninput: { let s = slide.clone(); let loc = locale.clone(); move |e: FormEvent| patch_question(doc, &s, &format!("question.choices.{i}.text"), |q| if let Some(cs) = choices_of(q) { set_text(&mut cs[i].text, &loc, e.value()) }) },
                        onblur: move |_| doc.seal(),
                        onkeydown: move |e| e.stop_propagation(),
                    }
                    button {
                        r#type: "button",
                        "aria-label": tr("Remove choice"),
                        disabled: choices.len() <= MIN_CHOICES,
                        onclick: question_setter(doc, &slide, "question.choices.remove", move |q, _: MouseEvent| if let Some(cs) = choices_of(q) { cs.remove(i); }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: choices.len() >= MAX_CHOICES,
            onclick: { let loc = locale.clone(); question_setter(doc, &slide, "question.choices.add", move |q, _: MouseEvent| if let Some(cs) = choices_of(q) {
                cs.push(AnswerChoice { id: Id::new(), text: Localized::single(&loc, "New choice"), correct: false, feedback: None })
            }) },
            {tr("+ Choice")}
        }
    }
}

/// Question part bounds, as `scormcraft-core` validates them.
const MIN_PAIRS: usize = 2;
const MAX_PAIRS: usize = 50;
const MAX_ANSWERS: usize = 50;
const MAX_ITEMS: usize = 50;
const MAX_ZONES: usize = 20;

fn pairs_of(q: &mut Question) -> Option<&mut Vec<MatchPair>> {
    match &mut q.kind {
        QuestionKind::Matching { pairs } => Some(pairs),
        _ => None,
    }
}

fn answers_of(q: &mut Question) -> Option<&mut Vec<AcceptedAnswer>> {
    match &mut q.kind {
        QuestionKind::FillInBlank { accepted_answers, .. } => Some(accepted_answers),
        _ => None,
    }
}

fn drag_drop_of(q: &mut Question) -> Option<(&mut Vec<DragItem>, &mut Vec<DropZone>)> {
    match &mut q.kind {
        QuestionKind::DragDrop { items, zones } => Some((items, zones)),
        _ => None,
    }
}

/// A one-line text input for a part of a question, its own undo step per
/// field.
#[component]
fn PartText(label: String, value: String, on_input: EventHandler<String>) -> Element {
    let doc = use_context::<Doc>();
    rsx! {
        input {
            r#type: "text",
            "aria-label": "{label}",
            value: "{value}",
            oninput: move |e: FormEvent| on_input.call(e.value()),
            onblur: move |_| doc.seal(),
            onkeydown: move |e| e.stop_propagation(),
        }
    }
}

/// The numbers a numeric question accepts.
#[component]
fn NumberRange(slide: Slide, min: f64, max: f64) -> Element {
    let doc = use_context::<Doc>();
    // One end pushes the other, so the range is never back to front.
    let set = move |slide: &Slide, low: bool, typed: String| {
        let Ok(n) = typed.trim().parse::<f64>() else { return };
        if !n.is_finite() {
            return;
        }
        let key = if low { "question.min" } else { "question.max" };
        patch_question(doc, slide, key, |q| {
            if let QuestionKind::Numeric { min, max } = &mut q.kind {
                if low {
                    *min = n;
                    *max = max.max(n);
                } else {
                    *max = n;
                    *min = min.min(n);
                }
            }
        });
    };
    let (a, b) = (slide.clone(), slide.clone());
    rsx! {
        p { class: "studio-muted", {tr("Any number in this range is right. For one exact answer, make both the same.")} }
        label { class: "studio-field", span { {tr("From")} }
            input { r#type: "number", step: "any", value: "{min}",
                onchange: move |e: FormEvent| set(&a, true, e.value()),
                onblur: move |_| doc.seal(),
                onkeydown: move |e| e.stop_propagation() }
        }
        label { class: "studio-field", span { {tr("To")} }
            input { r#type: "number", step: "any", value: "{max}",
                onchange: move |e: FormEvent| set(&b, false, e.value()),
                onblur: move |_| doc.seal(),
                onkeydown: move |e| e.stop_propagation() }
        }
    }
}

fn steps_of(q: &mut Question) -> Option<&mut Vec<SequenceItem>> {
    match &mut q.kind {
        QuestionKind::Sequence { items } => Some(items),
        _ => None,
    }
}

/// An ordering question's items, listed in the right order.
#[component]
fn SequenceEditor(slide: Slide, items: Vec<SequenceItem>, locale: String) -> Element {
    let doc = use_context::<Doc>();
    let count = items.len();
    rsx! {
        p { class: "studio-muted", {tr("List the items in the right order. Learners see them mixed up.")} }
        ol { class: "studio-choices",
            for (i, item) in items.iter().enumerate() {
                li { key: "{item.id}",
                    PartText {
                        label: trf!("Item {n}", n = i + 1),
                        value: item.label.get(&locale).unwrap_or_default().to_owned(),
                        on_input: { let s = slide.clone(); let loc = locale.clone(); move |v: String| patch_question(doc, &s, &format!("question.items.{i}.label"), |q| if let Some(xs) = steps_of(q) { set_text(&mut xs[i].label, &loc, v) }) },
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Move item {n} up", n = i + 1),
                        disabled: i == 0,
                        onclick: question_setter(doc, &slide, "question.items.move", move |q, _: MouseEvent| if let Some(xs) = steps_of(q) { xs.swap(i, i - 1); }),
                        "↑"
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Remove item {n}", n = i + 1),
                        disabled: count <= MIN_PAIRS,
                        onclick: question_setter(doc, &slide, "question.items.remove", move |q, _: MouseEvent| if let Some(xs) = steps_of(q) { xs.remove(i); }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: count >= MAX_ITEMS,
            onclick: { let loc = locale.clone(); question_setter(doc, &slide, "question.items.add", move |q, _: MouseEvent| if let Some(xs) = steps_of(q) {
                xs.push(SequenceItem { id: Id::new(), label: Localized::single(&loc, "Next step") })
            }) },
            {tr("+ Item")}
        }
    }
}

/// A matching question's pairs: each prompt and the answer it goes with. The
/// player shuffles the answers.
#[component]
fn PairsEditor(slide: Slide, pairs: Vec<MatchPair>, locale: String) -> Element {
    let doc = use_context::<Doc>();
    rsx! {
        p { class: "studio-muted", {tr("Each term on the left and the answer it goes with. Learners see the answers shuffled.")} }
        ol { class: "studio-choices studio-pairs",
            for (i, p) in pairs.iter().enumerate() {
                li { key: "{p.id}",
                    PartText {
                        label: trf!("Term {n}", n = i + 1),
                        value: p.prompt.get(&locale).unwrap_or_default().to_owned(),
                        on_input: { let s = slide.clone(); let loc = locale.clone(); move |v: String| patch_question(doc, &s, &format!("question.pairs.{i}.prompt"), |q| if let Some(ps) = pairs_of(q) { set_text(&mut ps[i].prompt, &loc, v) }) },
                    }
                    span { class: "studio-muted", "→" }
                    PartText {
                        label: trf!("Match {n}", n = i + 1),
                        value: p.matches.get(&locale).unwrap_or_default().to_owned(),
                        on_input: { let s = slide.clone(); let loc = locale.clone(); move |v: String| patch_question(doc, &s, &format!("question.pairs.{i}.match"), |q| if let Some(ps) = pairs_of(q) { set_text(&mut ps[i].matches, &loc, v) }) },
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Remove pair {n}", n = i + 1),
                        disabled: pairs.len() <= MIN_PAIRS,
                        onclick: question_setter(doc, &slide, "question.pairs.remove", move |q, _: MouseEvent| if let Some(ps) = pairs_of(q) { ps.remove(i); }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: pairs.len() >= MAX_PAIRS,
            onclick: { let loc = locale.clone(); question_setter(doc, &slide, "question.pairs.add", move |q, _: MouseEvent| if let Some(ps) = pairs_of(q) {
                ps.push(MatchPair { id: Id::new(), prompt: Localized::single(&loc, "New term"), matches: Localized::single(&loc, "Its match"), feedback: None })
            }) },
            {tr("+ Pair")}
        }
    }
}

/// A fill-in-the-blank question's accepted answers.
#[component]
fn AnswersEditor(slide: Slide, answers: Vec<AcceptedAnswer>, case_sensitive: bool) -> Element {
    let doc = use_context::<Doc>();
    rsx! {
        p { class: "studio-muted", {tr("Any of these answers is right. Spaces at either end don't count.")} }
        Check {
            label: tr("Capitals must match"),
            value: case_sensitive,
            on_change: question_setter(doc, &slide, "question.caseSensitive", |q, v: bool| if let QuestionKind::FillInBlank { case_sensitive, .. } = &mut q.kind { *case_sensitive = v }),
        }
        ol { class: "studio-choices",
            for (i, a) in answers.iter().enumerate() {
                li { key: "{i}",
                    PartText {
                        label: trf!("Accepted answer {n}", n = i + 1),
                        value: a.value.clone(),
                        on_input: { let s = slide.clone(); move |v: String| patch_question(doc, &s, &format!("question.acceptedAnswers.{i}"), |q| if let Some(xs) = answers_of(q) { xs[i].value = v }) },
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Remove answer {n}", n = i + 1),
                        disabled: answers.len() <= 1,
                        onclick: question_setter(doc, &slide, "question.acceptedAnswers.remove", move |q, _: MouseEvent| if let Some(xs) = answers_of(q) { xs.remove(i); }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: answers.len() >= MAX_ANSWERS,
            onclick: question_setter(doc, &slide, "question.acceptedAnswers.add", |q, _: MouseEvent| if let Some(xs) = answers_of(q) {
                xs.push(AcceptedAnswer { value: "another answer".into(), feedback: None })
            }),
            {tr("+ Answer")}
        }
    }
}

/// A drag-and-drop question: the zones, and the items with the zone each
/// belongs in.
#[component]
fn DragDropEditor(slide: Slide, items: Vec<DragItem>, zones: Vec<DropZone>, locale: String) -> Element {
    let doc = use_context::<Doc>();
    let zone_list: Vec<(String, String)> = zones.iter().map(|z| (z.id.clone(), z.label.get(&locale).unwrap_or(&z.id).to_owned())).collect();
    rsx! {
        h4 { class: "studio-subhead", {tr("Drop zones")} }
        ol { class: "studio-choices",
            for (i, z) in zones.iter().enumerate() {
                li { key: "{z.id}",
                    PartText {
                        label: trf!("Zone {n}", n = i + 1),
                        value: z.label.get(&locale).unwrap_or_default().to_owned(),
                        on_input: { let s = slide.clone(); let loc = locale.clone(); move |v: String| patch_question(doc, &s, &format!("question.zones.{i}"), |q| if let Some((_, zs)) = drag_drop_of(q) { set_text(&mut zs[i].label, &loc, v) }) },
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Remove zone {n}", n = i + 1),
                        disabled: zones.len() <= 1,
                        // Its items move to the first zone left.
                        onclick: question_setter(doc, &slide, "question.zones.remove", move |q, _: MouseEvent| if let Some((items, zs)) = drag_drop_of(q) {
                            let gone = zs.remove(i).id;
                            let first = zs[0].id.clone();
                            for item in items.iter_mut().filter(|it| it.zone == gone) {
                                item.zone = first.clone();
                            }
                        }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: zones.len() >= MAX_ZONES,
            onclick: { let loc = locale.clone(); question_setter(doc, &slide, "question.zones.add", move |q, _: MouseEvent| if let Some((_, zs)) = drag_drop_of(q) {
                let id = (1..).map(|n| format!("zone-{n}")).find(|id| zs.iter().all(|z| &z.id != id)).expect("a free id");
                zs.push(DropZone { id, label: Localized::single(&loc, "New zone"), feedback: None })
            }) },
            {tr("+ Zone")}
        }
        h4 { class: "studio-subhead", {tr("Items and where each goes")} }
        ol { class: "studio-choices",
            for (i, it) in items.iter().enumerate() {
                li { key: "{it.id}",
                    PartText {
                        label: trf!("Item {n}", n = i + 1),
                        value: it.label.get(&locale).unwrap_or_default().to_owned(),
                        on_input: { let s = slide.clone(); let loc = locale.clone(); move |v: String| patch_question(doc, &s, &format!("question.items.{i}"), |q| if let Some((its, _)) = drag_drop_of(q) { set_text(&mut its[i].label, &loc, v) }) },
                    }
                    select {
                        "aria-label": trf!("Zone for item {n}", n = i + 1),
                        onchange: question_setter(doc, &slide, "question.items.zone", move |q, e: FormEvent| if let Some((its, _)) = drag_drop_of(q) { its[i].zone = e.value() }),
                        for (id, name) in zone_list.clone() {
                            option { key: "{id}", value: "{id}", selected: it.zone == id, "{name}" }
                        }
                    }
                    button {
                        r#type: "button",
                        "aria-label": trf!("Remove item {n}", n = i + 1),
                        disabled: items.len() <= 1,
                        onclick: question_setter(doc, &slide, "question.items.remove", move |q, _: MouseEvent| if let Some((its, _)) = drag_drop_of(q) { its.remove(i); }),
                        "✕"
                    }
                }
            }
        }
        button {
            r#type: "button",
            class: "studio-button small ghost",
            disabled: items.len() >= MAX_ITEMS,
            onclick: { let loc = locale.clone(); question_setter(doc, &slide, "question.items.add", move |q, _: MouseEvent| if let Some((its, zs)) = drag_drop_of(q) {
                let zone = zs[0].id.clone();
                its.push(DragItem { id: Id::new(), label: Localized::single(&loc, "New item"), zone })
            }) },
            {tr("+ Item")}
        }
    }
}

const NAVIGATION_MODES: [(NavigationMode, &str, &str); 3] = [
    (NavigationMode::Linear, "linear", mark("Linear: finish each slide to move on")),
    (NavigationMode::Free, "free", mark("Free: go anywhere")),
    (NavigationMode::Locked, "locked", mark("Locked: revisit only")),
];

/// Passing score bound, as `scormcraft-core` validates it.
const MAX_PASSING_SCORE: f64 = 100.0;

/// Course settings, collapsed under the slide's properties.
#[component]
pub(super) fn CoursePanel() -> Element {
    rsx! {
        details { class: "studio-section",
            summary { {tr("Course settings")} }
            CourseSettings {}
        }
    }
}

/// The course's title, navigation mode and passing score.
#[component]
pub(crate) fn CourseSettings() -> Element {
    let doc = use_context::<Doc>();
    let (meta, navigation, scoring) = {
        let course = doc.course.read();
        (course.metadata.clone(), course.navigation.clone(), course.scoring.clone())
    };
    let locale = meta.language.to_string();
    let title = meta.title.get(&locale).unwrap_or_default().to_owned();
    let done = move |_| doc.seal();
    let mode = navigation.mode;
    let passing = scoring.passing_score;
    let graded = scoring.mode == ScoringMode::Graded;
    let scoring_mode = scoring.clone();
    rsx! {
        div { class: "studio-section",
            TextField {
                label: tr("Title"),
                value: title,
                on_change: move |v: String| {
                    let mut m = meta.clone();
                    set_text(&mut m.title, &locale, v);
                    doc.edit(Op::SetMetadata { metadata: m }, Some("course:metadata.title"));
                },
                on_done: done,
            }
            CourseLanguage {}
            label { class: "studio-field wide",
                span { {tr("Navigation")} }
                select {
                    onchange: move |e: FormEvent| {
                        let mut n = navigation.clone();
                        n.mode = NAVIGATION_MODES.iter().find(|m| m.1 == e.value()).map_or(NavigationMode::Linear, |m| m.0);
                        doc.edit(Op::SetNavigation { navigation: n }, None);
                    },
                    for (m, v, l) in NAVIGATION_MODES {
                        option { key: "{v}", value: v, selected: mode == m, {tr(l)} }
                    }
                }
            }
            label { class: "studio-field wide",
                span { {tr("Questions are")} }
                select {
                    title: tr("Graded questions count toward the score the LMS gets; a knowledge check is practice and never fails the course"),
                    onchange: {
                        move |e: FormEvent| {
                            let mut s = scoring_mode.clone();
                            s.mode = if e.value() == "check" { ScoringMode::KnowledgeCheck } else { ScoringMode::Graded };
                            doc.edit(Op::SetScoring { scoring: s }, None);
                        }
                    },
                    option { value: "graded", selected: graded, {tr("Graded (reported to the LMS)")} }
                    option { value: "check", selected: !graded, {tr("Knowledge check (practice)")} }
                }
            }
            NumberField {
                label: tr("Passing score %"),
                value: passing,
                on_change: move |v: f64| {
                    let mut s = scoring.clone();
                    s.passing_score = v.clamp(0.0, MAX_PASSING_SCORE);
                    doc.edit(Op::SetScoring { scoring: s }, Some("course:scoring.passingScore"));
                },
                on_done: done,
            }
        }
    }
}

/// The course's language: what the player's own words (Next, Submit,
/// Correct…) are shown in, and what the course says it is to the LMS.
/// Changing it moves the course's text to the new language, in one undoable
/// step; nothing is translated.
#[component]
fn CourseLanguage() -> Element {
    use crate::i18n::Lang;
    let doc = use_context::<Doc>();
    let current = doc.course.read().metadata.language.to_string();
    let known = scormcraft_player_ui::lang_for(&current);
    // A language the player has no words for yet still shows, as itself.
    let other = Lang::nearest(&current).is_none();
    rsx! {
        label { class: "studio-field wide",
            span { {tr("Language")} }
            select {
                title: tr("The language learners use. The player's buttons and messages follow it; your own text isn't translated."),
                onchange: move |e: FormEvent| {
                    let Some(l) = Lang::from_tag(&e.value()) else { return };
                    let Ok(key) = scormcraft_core::LocaleKey::try_from(l.tag()) else { return };
                    let moved = doc.course.read().with_language(key);
                    if let Some(c) = moved {
                        doc.edit(Op::ReplaceCourse { course: Box::new(c) }, None);
                    }
                },
                if other {
                    option { value: "{current}", selected: true, {trf!("Other ({code})", code = current)} }
                }
                for l in Lang::ALL {
                    option { key: "{l.tag()}", value: l.tag(), lang: l.tag(), selected: !other && l == known, {l.name()} }
                }
            }
        }
    }
}
