//! Question UI for quiz and quiz-pool slides. Matching and drag-drop use
//! selects, which work by keyboard and screen reader.

use crate::i18n::{mark, tr};
use std::collections::BTreeMap;

use dioxus::prelude::*;
use scormcraft_core::schema::{SequenceItem, AnswerChoice, DragItem, DropZone, MatchPair, Question, QuestionKind, Widget};
use scormcraft_core::Id;
use scormcraft_player::{Answer, Input};

use crate::app::Ctl;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::shell::Shell;

/// The slide's questions, in a panel over it. With `all` false, questions
/// placed on the slide itself (see [`PlacedQuestions`]) are left out.
#[component]
pub fn QuizPanel(all: bool) -> Element {
    let ctl = use_context::<Ctl>();
    let questions: Vec<Question> =
        ctl.engine.read().slide_questions().into_iter().filter(|q| all || q.base.placement.is_none()).cloned().collect();
    let epoch = *ctl.retry_epoch.read();
    rsx! {
        // Keys typed here belong to the question: arrows move between choices
        // and text is an answer, not a key press or a slide change.
        section { class: "scormcraft-quiz", "aria-label": tr("Questions"), onkeydown: move |e| e.stop_propagation(),
            for q in questions {
                QuestionView { key: "{q.base.id}-{epoch}", question: q.clone() }
            }
        }
    }
}

/// Questions asked on the slide itself, each choice in the box its
/// placement gives it, over the slide at its authored size. The slide's own
/// blocks show the prompt and the Submit button.
#[component]
pub fn PlacedQuestions() -> Element {
    let ctl = use_context::<Ctl>();
    let questions: Vec<Question> = ctl.engine.read().slide_questions().into_iter().filter(|q| q.base.placement.is_some()).cloned().collect();
    let epoch = *ctl.retry_epoch.read();
    rsx! {
        for q in questions {
            PlacedQuestion { key: "{q.base.id}-{epoch}", question: q.clone() }
        }
    }
}

#[component]
fn PlacedQuestion(question: Question) -> Element {
    let ctl = use_context::<Ctl>();
    let mut drafts = ctl.drafts;
    let mut picked = use_signal(Vec::<Id>::new);
    let (QuestionKind::MultipleChoice { choices, allow_multiple }, Some(place)) = (&question.kind, &question.base.placement) else {
        return rsx! {};
    };
    let qid = question.base.id.clone();
    let reveal = ctl.last_grade.read().as_ref().is_some_and(|g| g.id == qid && !g.grade.correct && g.left == Some(0));
    let multiple = *allow_multiple;
    let kind = if multiple { "checkbox" } else { "radio" };
    let font = place.style.as_ref().map(scormcraft_render::css::font).unwrap_or_default();
    let accent = place.accent.as_ref().map(|c| format!("--scormcraft-accent:{c};")).unwrap_or_default();
    let prompt = ctl.text(&question.base.prompt);
    rsx! {
        fieldset { class: "scormcraft-placed-question", style: "{accent}",
            legend { class: "scormcraft-placed-prompt", "{prompt}" }
            for (c, b) in choices.iter().zip(place.choices.iter()) {
                label {
                    key: "{c.id}",
                    class: if reveal && c.correct { "scormcraft-placed-choice right" } else { "scormcraft-placed-choice" },
                    style: "left:{b.position.x}px;top:{b.position.y}px;width:{b.size.width}px;height:{b.size.height}px;{font}",
                    input {
                        r#type: kind,
                        name: "placed-{qid}",
                        checked: picked.read().contains(&c.id),
                        onchange: {
                            let (id, qid) = (c.id.clone(), qid.clone());
                            move |_| {
                                let mut sel = picked.write();
                                if multiple {
                                    if let Some(i) = sel.iter().position(|x| x == &id) { sel.remove(i); } else { sel.push(id.clone()); }
                                } else {
                                    *sel = vec![id.clone()];
                                }
                                drafts.write().insert(qid.clone(), Answer::Choices(sel.clone()));
                            }
                        },
                    }
                    span { "{ctl.text(&c.text)}" }
                }
            }
        }
    }
}

/// The answer submitted before the learner has touched the inputs, which
/// the engine rejects as incomplete. True/false has none: submitting without
/// a pick is caught here.
pub(crate) fn unanswered(kind: &QuestionKind) -> Option<Answer> {
    match kind {
        QuestionKind::MultipleChoice { .. } => Some(Answer::Choices(Vec::new())),
        QuestionKind::TrueFalse { .. } => None,
        QuestionKind::FillInBlank { .. } => Some(Answer::Text(String::new())),
        QuestionKind::Matching { .. } => Some(Answer::Pairs(BTreeMap::new())),
        QuestionKind::DragDrop { .. } => Some(Answer::Placement(BTreeMap::new())),
        QuestionKind::Numeric { .. } => Some(Answer::Text(String::new())),
        QuestionKind::Sequence { .. } => Some(Answer::Choices(Vec::new())),
    }
}

/// What the theme calls the Submit button (`theme.questionChrome.submitLabel`).
pub(crate) fn theme_submit_label(ctl: &Ctl) -> Option<String> {
    let engine = ctl.engine.peek();
    engine.course().theme.question_chrome.as_ref()?.submit_label.clone().filter(|l| !l.trim().is_empty())
}

/// One question: its prompt, the inputs for its type, Submit, and the grade.
/// The inputs report the answer so far; Submit sends it.
#[component]
fn QuestionView(question: Question) -> Element {
    let ctl = use_context::<Ctl>();
    let shell = use_context::<Shell>();
    let qid = question.base.id.clone();
    let mut drafts = ctl.drafts;
    let record = ctl.engine.read().state().answers.get(&qid).cloned();
    // After the last try, the right answer is shown.
    let reveal = ctl.last_grade.read().as_ref().is_some_and(|g| g.id == qid && !g.grade.correct && g.left == Some(0));
    let prompt = ctl.text(&question.base.prompt);
    let name = format!("q-{qid}");
    let on_answer = {
        let qid = qid.clone();
        move |a: Answer| {
            drafts.write().insert(qid.clone(), a);
        }
    };
    let submit_label = theme_submit_label(&ctl).unwrap_or_else(|| tr("Submit").into());
    // A Submit button elsewhere in the chrome takes this one's place.
    let outside = shell.layout().regions().iter().any(|(_, r)| r.widgets.iter().any(|w| matches!(w, Widget::Submit { .. })));

    let body = match &question.kind {
        QuestionKind::MultipleChoice { choices, allow_multiple } => {
            rsx! { ChoiceInputs { name, choices: choices.clone(), multiple: *allow_multiple, reveal, on_answer } }
        }
        QuestionKind::TrueFalse { correct_answer } => rsx! { TrueFalseInputs { name, reveal: reveal.then_some(*correct_answer), on_answer } },
        QuestionKind::FillInBlank { .. } => rsx! { TextInput { on_answer } },
        QuestionKind::Matching { pairs } => rsx! { MatchingInputs { pairs: pairs.clone(), on_answer } },
        QuestionKind::Numeric { .. } => rsx! { NumberInput { on_answer } },
        QuestionKind::Sequence { items } => rsx! { SequenceInputs { items: items.clone(), on_answer } },
        QuestionKind::DragDrop { items, zones } => {
            rsx! { PlacementInputs { items: items.clone(), zones: zones.clone(), on_answer } }
        }
    };

    let kind = question.kind.clone();
    let submit = move |_| match drafts.peek().get(&qid).cloned().or_else(|| unanswered(&kind)) {
        Some(answer) => ctl.send(Input::Submit { id: qid.clone(), answer }),
        None => {
            let mut toast = ctl.toast;
            toast.set(Some(crate::app::Toast {
                text: tr("Please answer before submitting.").into(),
                style: scormcraft_core::schema::FeedbackStyle::Info,
            }));
        }
    };

    rsx! {
        fieldset { class: "scormcraft-question",
            legend { "{prompt}" }
            {body}
            div { class: "scormcraft-question-footer",
                if !outside {
                    button { r#type: "button", class: "scormcraft-button", onclick: submit, "{submit_label}" }
                }
                if let Some(r) = record {
                    span { class: "scormcraft-attempts", {trf!("Attempt {n}", n = r.attempts)} }
                }
            }
        }
    }
}

/// Radio buttons, or checkboxes when more than one answer is allowed.
#[component]
fn ChoiceInputs(name: String, choices: Vec<AnswerChoice>, multiple: bool, reveal: bool, on_answer: EventHandler<Answer>) -> Element {
    let ctl = use_context::<Ctl>();
    let mut picked = use_signal(Vec::<Id>::new);
    let kind = if multiple { "checkbox" } else { "radio" };
    rsx! {
        for c in choices.iter() {
            label { key: "{c.id}", class: if reveal && c.correct { "scormcraft-choice right" } else { "scormcraft-choice" },
                input {
                    r#type: kind,
                    name: "{name}",
                    checked: picked.read().contains(&c.id),
                    onchange: {
                        let id = c.id.clone();
                        move |_| {
                            let mut sel = picked.write();
                            if multiple {
                                if let Some(i) = sel.iter().position(|x| x == &id) { sel.remove(i); } else { sel.push(id.clone()); }
                            } else {
                                *sel = vec![id.clone()];
                            }
                            on_answer.call(Answer::Choices(sel.clone()));
                        }
                    },
                }
                span { "{ctl.text(&c.text)}" }
            }
        }
    }
}

#[component]
fn TrueFalseInputs(name: String, reveal: Option<bool>, on_answer: EventHandler<Answer>) -> Element {
    let mut picked = use_signal(|| None::<bool>);
    rsx! {
        for (label, value) in [(mark("True"), true), (mark("False"), false)] {
            label { key: "{label}", class: if reveal == Some(value) { "scormcraft-choice right" } else { "scormcraft-choice" },
                input {
                    r#type: "radio",
                    name: "{name}",
                    checked: picked() == Some(value),
                    onchange: move |_| {
                        picked.set(Some(value));
                        on_answer.call(Answer::TrueFalse(value));
                    },
                }
                span { {tr(label)} }
            }
        }
    }
}

#[component]
fn TextInput(on_answer: EventHandler<Answer>) -> Element {
    let mut text = use_signal(String::new);
    rsx! {
        input {
            class: "scormcraft-text",
            r#type: "text",
            "aria-label": tr("Your answer"),
            value: "{text}",
            oninput: move |e| {
                text.set(e.value());
                on_answer.call(Answer::Text(e.value()));
            },
        }
    }
}

/// A select per prompt, offering every match.
/// A number box, which shows a numeric keypad on touch screens.
#[component]
fn NumberInput(on_answer: EventHandler<Answer>) -> Element {
    rsx! {
        input {
            r#type: "number",
            step: "any",
            class: "scormcraft-text",
            "aria-label": tr("Your answer"),
            oninput: move |e: FormEvent| on_answer.call(Answer::Text(e.value())),
        }
    }
}

/// Items to put in order, moved with buttons so that touch and keyboard work
/// as well as a mouse does.
#[component]
fn SequenceInputs(items: Vec<SequenceItem>, on_answer: EventHandler<Answer>) -> Element {
    let ctl = use_context::<Ctl>();
    let ids: Vec<Id> = items.iter().map(|i| i.id.clone()).collect();
    let mut order = use_signal(move || mixed(ids));
    // What is on screen is an answer, so Submit works without a move.
    use_effect(move || on_answer.call(Answer::Choices(order.read().clone())));
    let count = items.len();
    rsx! {
        ol { class: "scormcraft-sequence",
            for (i, id) in order.read().iter().cloned().enumerate() {
                if let Some(item) = items.iter().find(|x| x.id == id) {
                    li { key: "{id}", class: "scormcraft-choice",
                        span { "{ctl.text(&item.label)}" }
                        button { r#type: "button", disabled: i == 0, "aria-label": trf!("Move {item} up", item = ctl.text(&item.label)),
                            onclick: move |_| order.write().swap(i, i - 1), "↑" }
                        button { r#type: "button", disabled: i + 1 == count, "aria-label": trf!("Move {item} down", item = ctl.text(&item.label)),
                            onclick: move |_| order.write().swap(i, i + 1), "↓" }
                    }
                }
            }
        }
    }
}

/// `ids` in an order that is never the one given: sorted by id, which is
/// random, and turned once if that happens to be the answer.
fn mixed(ids: Vec<Id>) -> Vec<Id> {
    let mut out = ids.clone();
    out.sort();
    if out == ids && out.len() > 1 {
        out.rotate_left(1);
    }
    out
}

#[component]
fn MatchingInputs(pairs: Vec<MatchPair>, on_answer: EventHandler<Answer>) -> Element {
    let ctl = use_context::<Ctl>();
    let mut chosen = use_signal(BTreeMap::<Id, Id>::new);
    // Offer the matches in a different order than the prompts.
    let mut options: Vec<_> = pairs.iter().map(|p| (p.id.clone(), ctl.text(&p.matches))).collect();
    options.reverse();
    rsx! {
        for p in pairs.iter() {
            label { key: "{p.id}", class: "scormcraft-match",
                span { "{ctl.text(&p.prompt)}" }
                select {
                    onchange: {
                        let id = p.id.clone();
                        move |e: Event<FormData>| {
                            let mut map = chosen.write();
                            // Back to "Choose…" clears the pick instead of keeping the old one.
                            match Id::try_from(e.value()) {
                                Ok(v) => { map.insert(id.clone(), v); }
                                Err(_) => { map.remove(&id); }
                            }
                            on_answer.call(Answer::Pairs(map.clone()));
                        }
                    },
                    option { value: "", {tr("Choose…")} }
                    for (oid, otext) in options.iter() {
                        option { key: "{oid}", value: "{oid}", "{otext}" }
                    }
                }
            }
        }
    }
}

/// A select per item, offering every drop zone.
#[component]
fn PlacementInputs(items: Vec<DragItem>, zones: Vec<DropZone>, on_answer: EventHandler<Answer>) -> Element {
    let ctl = use_context::<Ctl>();
    let mut placed = use_signal(BTreeMap::<Id, String>::new);
    rsx! {
        for item in items.iter() {
            label { key: "{item.id}", class: "scormcraft-match",
                span { "{ctl.text(&item.label)}" }
                select {
                    onchange: {
                        let id = item.id.clone();
                        move |e: Event<FormData>| {
                            let zone = e.value();
                            let mut map = placed.write();
                            // "Choose…" has an empty value: that is unplaced, not a wrong zone.
                            if zone.is_empty() { map.remove(&id); } else { map.insert(id.clone(), zone); }
                            on_answer.call(Answer::Placement(map.clone()));
                        }
                    },
                    option { value: "", {tr("Choose…")} }
                    for z in zones.iter() {
                        option { key: "{z.id}", value: "{z.id}", "{ctl.text(&z.label)}" }
                    }
                }
            }
        }
    }
}

/// The verdict on an answer, over the page: correct or not quite, what the
/// author said about it, and the way on.
#[component]
pub fn FeedbackDialog() -> Element {
    let ctl = use_context::<Ctl>();
    let Some(g) = ctl.last_grade.read().clone() else { return rsx! {} };
    let correct = g.grade.correct;
    // A wrong answer with tries left can be tried again.
    let retry = !correct && g.left != Some(0);
    // A wrong answer can also be reviewed, when the author set a slide for it.
    let review = if correct { None } else { ctl.engine.peek().remediation(&g.id).cloned() };
    let title = if correct { tr("Correct") } else { tr("Not quite") };
    let body = match &g.grade.feedback {
        Some(f) => ctl.text(f),
        None if correct => tr("That's right.").to_owned(),
        None if retry => tr("That isn't right. Take another look and try again.").to_owned(),
        None => tr("That isn't right. The correct answer is now marked.").to_owned(),
    };
    let tries = g.left.map(|n| if n == 1 { tr("1 try left").to_owned() } else { trf!("{count} tries left", count = n) });
    let close = move || {
        let mut open = ctl.feedback_open;
        open.set(false);
    };
    rsx! {
        div { class: "scormcraft-scrim" }
        Dialog {
            label: title,
            class: if correct { "scormcraft-feedback-dialog correct" } else { "scormcraft-feedback-dialog incorrect" },
            role: "alertdialog",
            on_close: move |_| close(),
            div { class: "scormcraft-feedback-bar" }
            div { class: "scormcraft-feedback-body",
                div { class: "scormcraft-feedback-title",
                    span { class: "scormcraft-badge-icon", "aria-hidden": "true",
                        Icon { path: if correct { icons::CHECK } else { icons::ALERT }, size: 24, stroke: 2.6 }
                    }
                    h2 { "{title}" }
                }
                p { class: "scormcraft-feedback-text", "{body}" }
                if let Some(t) = tries.filter(|_| retry) {
                    p { class: "scormcraft-attempts", "{t}" }
                }
                div { class: "scormcraft-modal-actions",
                    if review.is_some() {
                        button {
                            r#type: "button",
                            class: "scormcraft-button secondary",
                            onclick: {
                                let id = g.id.clone();
                                move |_| {
                                    close();
                                    ctl.send(Input::Remediate { question_id: id.clone() });
                                }
                            },
                            {tr("Review the topic")}
                        }
                    }
                    if retry {
                        button {
                            r#type: "button",
                            class: "scormcraft-button",
                            onclick: {
                                let id = g.id.clone();
                                move |_| {
                                    let mut ctl = ctl;
                                    ctl.drafts.write().remove(&id);
                                    ctl.retry_epoch += 1;
                                    close();
                                }
                            },
                            {tr("Try again")}
                        }
                    } else {
                        button {
                            r#type: "button",
                            class: "scormcraft-button",
                            onclick: move |_| {
                                close();
                                // On to the next slide, when this one's work is done.
                                let engine = ctl.engine.read();
                                let done = engine.slide_complete(engine.current_slide());
                                drop(engine);
                                if done {
                                    ctl.send(Input::Next);
                                }
                            },
                            {tr("Continue")}
                        }
                    }
                }
            }
        }
    }
}
