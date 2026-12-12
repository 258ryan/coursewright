//! Grading for questions and freeform interactions.
//!
//! Multiple choice, true/false and fill-in-blank are all-or-nothing, with
//! `incorrectPoints` awarded on a wrong answer. Matching and drag-drop give
//! proportional credit. An incomplete answer is an error, not a wrong
//! answer, so it never uses up an attempt.

use std::collections::{BTreeMap, HashSet};

use scormcraft_core::schema::{
    AcceptedAnswer, AnswerChoice, DragItem, DropZone, FreeformInteraction, LocalizedString, MatchPair, Question,
    QuestionFeedback, QuestionKind,
};
use scormcraft_core::Id;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum Answer {
    /// Selected choice ids (multiple choice), block ids (pick-one/many,
    /// hotspot) or block ids in order (sequence).
    Choices(Vec<Id>),
    TrueFalse(bool),
    Text(String),
    /// Matching: each pair's id to the id of the pair whose `match` the
    /// learner chose for it.
    Pairs(BTreeMap<Id, Id>),
    /// Drag-drop: item (or block) id to zone id.
    Placement(BTreeMap<Id, String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grade {
    pub correct: bool,
    pub earned: f64,
    pub possible: f64,
    /// The most specific feedback that applies, if the author wrote any.
    pub feedback: Option<LocalizedString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradeError {
    /// Nothing selected, or not every item placed or matched.
    Incomplete,
    /// The answer's shape doesn't fit the question type.
    WrongShape,
}

/// Points for a freeform interaction, which has no points field of its own.
pub const FREEFORM_POINTS: f64 = 10.0;

pub fn grade_question(q: &Question, answer: &Answer) -> Result<Grade, GradeError> {
    let marks = Marks { possible: q.base.points, wrong: q.base.incorrect_points, feedback: q.base.feedback.as_ref() };
    match (&q.kind, answer) {
        (QuestionKind::MultipleChoice { choices, allow_multiple }, Answer::Choices(selected)) => {
            grade_multiple_choice(&marks, choices, *allow_multiple, selected)
        }
        (QuestionKind::TrueFalse { correct_answer }, Answer::TrueFalse(b)) => Ok(marks.all_or_nothing(b == correct_answer, None)),
        (QuestionKind::FillInBlank { accepted_answers, case_sensitive }, Answer::Text(text)) => {
            grade_fill_in_blank(&marks, accepted_answers, *case_sensitive, text)
        }
        (QuestionKind::Matching { pairs }, Answer::Pairs(chosen)) => grade_matching(&marks, pairs, chosen),
        (QuestionKind::DragDrop { items, zones }, Answer::Placement(placed)) => grade_drag_drop(&marks, items, zones, placed),
        (QuestionKind::Numeric { min, max }, Answer::Text(text)) => match text.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(marks.all_or_nothing(n >= *min && n <= *max, None)),
            _ => Err(GradeError::Incomplete),
        },
        (QuestionKind::Sequence { items }, Answer::Choices(order)) => {
            if order.len() != items.len() {
                return Err(GradeError::Incomplete);
            }
            Ok(marks.all_or_nothing(order.iter().eq(items.iter().map(|i| &i.id)), None))
        }
        _ => Err(GradeError::WrongShape),
    }
}

/// A question's points and its question-level feedback.
struct Marks<'a> {
    possible: f64,
    /// `incorrectPoints`, for all-or-nothing types.
    wrong: f64,
    feedback: Option<&'a QuestionFeedback>,
}

impl Marks<'_> {
    /// The question's correct or incorrect feedback.
    fn overall(&self, correct: bool) -> Option<LocalizedString> {
        self.feedback.and_then(|f| if correct { f.correct.clone() } else { f.incorrect.clone() })
    }

    /// Full points or `incorrectPoints`; `specific` feedback (a choice's or
    /// an accepted answer's) wins over the question's.
    fn all_or_nothing(&self, correct: bool, specific: Option<LocalizedString>) -> Grade {
        Grade {
            correct,
            earned: if correct { self.possible } else { self.wrong },
            possible: self.possible,
            feedback: specific.or_else(|| self.overall(correct)),
        }
    }

    /// `right` of `total` parts, rounded to whole points; `specific`
    /// feedback wins over the question's.
    fn proportional(&self, right: usize, total: usize, specific: Option<LocalizedString>) -> Grade {
        let correct = right == total;
        Grade {
            correct,
            earned: if total == 0 { 0.0 } else { (right as f64 / total as f64 * self.possible).round() },
            possible: self.possible,
            feedback: specific.or_else(|| self.overall(correct)),
        }
    }
}

fn grade_multiple_choice(marks: &Marks, choices: &[AnswerChoice], allow_multiple: bool, selected: &[Id]) -> Result<Grade, GradeError> {
    if selected.is_empty() {
        return Err(GradeError::Incomplete);
    }
    if !allow_multiple && selected.len() > 1 {
        return Err(GradeError::WrongShape);
    }
    let picked: HashSet<&Id> = selected.iter().collect();
    if picked.iter().any(|id| !choices.iter().any(|c| &c.id == *id)) {
        return Err(GradeError::WrongShape);
    }
    let right: HashSet<&Id> = choices.iter().filter(|c| c.correct).map(|c| &c.id).collect();
    let specific = choices.iter().find(|c| picked.contains(&c.id) && c.feedback.is_some()).and_then(|c| c.feedback.clone());
    Ok(marks.all_or_nothing(picked == right, specific))
}

/// Both sides are trimmed; unless `case_sensitive`, case is ignored.
fn grade_fill_in_blank(marks: &Marks, accepted: &[AcceptedAnswer], case_sensitive: bool, text: &str) -> Result<Grade, GradeError> {
    let given = text.trim();
    if given.is_empty() {
        return Err(GradeError::Incomplete);
    }
    let matched = accepted.iter().find(|a| same_text(&a.value, given, case_sensitive));
    Ok(marks.all_or_nothing(matched.is_some(), matched.and_then(|a| a.feedback.clone())))
}

fn same_text(accepted: &str, given: &str, case_sensitive: bool) -> bool {
    if case_sensitive { accepted.trim() == given } else { accepted.trim().to_lowercase() == given.to_lowercase() }
}

/// Feedback comes from the first mismatched pair. `incorrectPoints` is not
/// applied (proportional credit only).
fn grade_matching(marks: &Marks, pairs: &[MatchPair], chosen: &BTreeMap<Id, Id>) -> Result<Grade, GradeError> {
    if pairs.iter().any(|p| !chosen.contains_key(&p.id)) {
        return Err(GradeError::Incomplete);
    }
    let right = pairs.iter().filter(|p| chosen.get(&p.id) == Some(&p.id)).count();
    let first_wrong = pairs.iter().find(|p| chosen.get(&p.id) != Some(&p.id));
    Ok(marks.proportional(right, pairs.len(), first_wrong.and_then(|p| p.feedback.clone())))
}

/// Feedback comes from the zone the first misplaced item was dropped on.
fn grade_drag_drop(marks: &Marks, items: &[DragItem], zones: &[DropZone], placed: &BTreeMap<Id, String>) -> Result<Grade, GradeError> {
    if items.iter().any(|i| !placed.contains_key(&i.id)) {
        return Err(GradeError::Incomplete);
    }
    let right = items.iter().filter(|i| placed.get(&i.id) == Some(&i.zone)).count();
    let wrong_zone = items
        .iter()
        .find(|i| placed.get(&i.id) != Some(&i.zone))
        .and_then(|i| zones.iter().find(|z| Some(&z.id) == placed.get(&i.id)));
    Ok(marks.proportional(right, items.len(), wrong_zone.and_then(|z| z.feedback.clone())))
}

/// Grade a slide's freeform interaction. All-or-nothing, out of
/// [`FREEFORM_POINTS`].
pub fn grade_freeform(f: &FreeformInteraction, answer: &Answer) -> Result<Grade, GradeError> {
    let correct = match (f, answer) {
        (FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices }, Answer::Choices(sel)) => {
            if sel.is_empty() {
                return Err(GradeError::Incomplete);
            }
            if matches!(f, FreeformInteraction::PickOne { .. }) && sel.len() > 1 {
                return Err(GradeError::WrongShape);
            }
            let picked: HashSet<&Id> = sel.iter().collect();
            let right: HashSet<&Id> = choices.iter().filter(|c| c.correct).map(|c| &c.block_id).collect();
            picked == right
        }
        (FreeformInteraction::TextEntry { accepted_answers, case_sensitive, .. }, Answer::Text(t)) => {
            let given = t.trim();
            if given.is_empty() {
                return Err(GradeError::Incomplete);
            }
            accepted_answers
                .iter()
                .any(|a| if *case_sensitive { a.trim() == given } else { a.trim().to_lowercase() == given.to_lowercase() })
        }
        (FreeformInteraction::DragDrop { items, .. }, Answer::Placement(placed)) => {
            if items.iter().any(|i| !placed.contains_key(&i.block_id)) {
                return Err(GradeError::Incomplete);
            }
            items.iter().all(|i| placed.get(&i.block_id) == Some(&i.target_zone))
        }
        (FreeformInteraction::Hotspot { correct_block_ids }, Answer::Choices(clicked)) => {
            if clicked.is_empty() {
                return Err(GradeError::Incomplete);
            }
            clicked.iter().all(|c| correct_block_ids.contains(c))
        }
        (FreeformInteraction::Sequence { ordered_block_ids }, Answer::Choices(order)) => {
            if order.len() != ordered_block_ids.len() {
                return Err(GradeError::Incomplete);
            }
            order == ordered_block_ids
        }
        _ => return Err(GradeError::WrongShape),
    };
    Ok(Grade { correct, earned: if correct { FREEFORM_POINTS } else { 0.0 }, possible: FREEFORM_POINTS, feedback: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(n: u32) -> Id {
        Id::try_from(format!("{n:08x}-0000-4000-8000-000000000000")).unwrap()
    }

    fn q(v: serde_json::Value) -> Question {
        let mut base = json!({ "id": id(100).to_string(), "prompt": { "en": "?" } });
        base.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn multiple_choice() {
        let mc = q(json!({ "type": "multiple-choice", "incorrectPoints": -2, "choices": [
            { "id": id(1).to_string(), "text": { "en": "A" }, "correct": true },
            { "id": id(2).to_string(), "text": { "en": "B" }, "feedback": { "en": "Not B" } }
        ]}));
        let g = grade_question(&mc, &Answer::Choices(vec![id(1)])).unwrap();
        assert!(g.correct && g.earned == 10.0);
        let g = grade_question(&mc, &Answer::Choices(vec![id(2)])).unwrap();
        assert!(!g.correct && g.earned == -2.0);
        assert_eq!(g.feedback.unwrap().get("en"), Some("Not B"));
        assert_eq!(grade_question(&mc, &Answer::Choices(vec![])), Err(GradeError::Incomplete));
        assert_eq!(grade_question(&mc, &Answer::Choices(vec![id(1), id(2)])), Err(GradeError::WrongShape));
        assert_eq!(grade_question(&mc, &Answer::Choices(vec![id(9)])), Err(GradeError::WrongShape));
        assert_eq!(grade_question(&mc, &Answer::TrueFalse(true)), Err(GradeError::WrongShape));
    }

    #[test]
    fn fill_in_blank_trims_and_ignores_case() {
        let fib = q(json!({ "type": "fill-in-blank", "acceptedAnswers": [{ "value": "Paris" }] }));
        assert!(grade_question(&fib, &Answer::Text("  paris ".into())).unwrap().correct);
        assert!(!grade_question(&fib, &Answer::Text("Vader".into())).unwrap().correct);
        assert_eq!(grade_question(&fib, &Answer::Text("   ".into())), Err(GradeError::Incomplete));
    }

    #[test]
    fn matching_gives_partial_credit() {
        let m = q(json!({ "type": "matching", "pairs": [
            { "id": id(1).to_string(), "prompt": { "en": "a" }, "match": { "en": "1" } },
            { "id": id(2).to_string(), "prompt": { "en": "b" }, "match": { "en": "2" } },
            { "id": id(3).to_string(), "prompt": { "en": "c" }, "match": { "en": "3" }, "feedback": { "en": "c is 3" } },
            { "id": id(4).to_string(), "prompt": { "en": "d" }, "match": { "en": "4" } }
        ]}));
        let half = BTreeMap::from([(id(1), id(1)), (id(2), id(2)), (id(3), id(4)), (id(4), id(3))]);
        let g = grade_question(&m, &Answer::Pairs(half)).unwrap();
        assert_eq!((g.correct, g.earned), (false, 5.0));
        assert_eq!(g.feedback.unwrap().get("en"), Some("c is 3"));
        let partial = BTreeMap::from([(id(1), id(1))]);
        assert_eq!(grade_question(&m, &Answer::Pairs(partial)), Err(GradeError::Incomplete));
    }

    #[test]
    fn true_false_and_overall_feedback() {
        let tf = q(json!({ "type": "true-false", "correctAnswer": false, "points": 4,
            "feedback": { "correct": { "en": "Yes" }, "incorrect": { "en": "No" } } }));
        let g = grade_question(&tf, &Answer::TrueFalse(false)).unwrap();
        assert_eq!((g.correct, g.earned, g.possible), (true, 4.0, 4.0));
        assert_eq!(g.feedback.unwrap().get("en"), Some("Yes"));
        let g = grade_question(&tf, &Answer::TrueFalse(true)).unwrap();
        assert_eq!((g.correct, g.earned), (false, 0.0));
        assert_eq!(g.feedback.unwrap().get("en"), Some("No"));
        assert_eq!(grade_question(&tf, &Answer::Text("false".into())), Err(GradeError::WrongShape));

        // A choice's own feedback wins over the question's; without one, the
        // question's applies.
        let mc = q(json!({ "type": "multiple-choice", "allowMultiple": true,
            "feedback": { "incorrect": { "en": "Overall" } }, "choices": [
            { "id": id(1).to_string(), "text": { "en": "A" }, "correct": true },
            { "id": id(2).to_string(), "text": { "en": "B" }, "correct": true },
            { "id": id(3).to_string(), "text": { "en": "C" } }
        ]}));
        let g = grade_question(&mc, &Answer::Choices(vec![id(1)])).unwrap();
        assert!(!g.correct);
        assert_eq!(g.feedback.unwrap().get("en"), Some("Overall"));
        assert!(grade_question(&mc, &Answer::Choices(vec![id(2), id(1)])).unwrap().correct);
    }

    #[test]
    fn fill_in_blank_case_and_answer_feedback() {
        let fib = q(json!({ "type": "fill-in-blank", "caseSensitive": true,
            "acceptedAnswers": [{ "value": " Paris ", "feedback": { "en": "Wise" } }] }));
        let g = grade_question(&fib, &Answer::Text("Paris".into())).unwrap();
        assert!(g.correct);
        assert_eq!(g.feedback.unwrap().get("en"), Some("Wise"));
        assert!(!grade_question(&fib, &Answer::Text("paris".into())).unwrap().correct);
    }

    #[test]
    fn drag_drop_gives_partial_credit_and_zone_feedback() {
        let dd = q(json!({ "type": "drag-drop", "points": 9,
            "feedback": { "correct": { "en": "All placed" } },
            "items": [
                { "id": id(1).to_string(), "label": { "en": "a" }, "zone": "left" },
                { "id": id(2).to_string(), "label": { "en": "b" }, "zone": "left" },
                { "id": id(3).to_string(), "label": { "en": "c" }, "zone": "right" }
            ],
            "zones": [
                { "id": "left", "label": { "en": "L" }, "feedback": { "en": "Not left" } },
                { "id": "right", "label": { "en": "R" } }
            ] }));
        let place = |zones: [&str; 3]| Answer::Placement((1..=3).map(id).zip(zones.map(String::from)).collect());
        let g = grade_question(&dd, &place(["left", "right", "left"])).unwrap();
        assert_eq!((g.correct, g.earned, g.possible), (false, 3.0, 9.0));
        assert_eq!(g.feedback, None, "the first misplaced item went to a zone without feedback");
        let g = grade_question(&dd, &place(["left", "left", "left"])).unwrap();
        assert_eq!((g.correct, g.earned), (false, 6.0));
        assert_eq!(g.feedback.unwrap().get("en"), Some("Not left"));
        let g = grade_question(&dd, &place(["left", "left", "right"])).unwrap();
        assert_eq!((g.correct, g.earned), (true, 9.0));
        assert_eq!(g.feedback.unwrap().get("en"), Some("All placed"));
        let partial = Answer::Placement(BTreeMap::from([(id(1), "left".to_string())]));
        assert_eq!(grade_question(&dd, &partial), Err(GradeError::Incomplete));
    }

    #[test]
    fn freeform_sequence_and_picks() {
        let seq: FreeformInteraction = serde_json::from_value(json!({ "type": "sequence",
            "orderedBlockIds": [id(1).to_string(), id(2).to_string(), id(3).to_string()] })).unwrap();
        assert!(grade_freeform(&seq, &Answer::Choices(vec![id(1), id(2), id(3)])).unwrap().correct);
        assert!(!grade_freeform(&seq, &Answer::Choices(vec![id(2), id(1), id(3)])).unwrap().correct);
        assert_eq!(grade_freeform(&seq, &Answer::Choices(vec![id(1)])), Err(GradeError::Incomplete));

        let pick: FreeformInteraction = serde_json::from_value(json!({ "type": "pick-many", "choices": [
            { "blockId": id(1).to_string(), "correct": true },
            { "blockId": id(2).to_string(), "correct": true },
            { "blockId": id(3).to_string() }
        ]})).unwrap();
        assert!(grade_freeform(&pick, &Answer::Choices(vec![id(2), id(1)])).unwrap().correct);
        assert!(!grade_freeform(&pick, &Answer::Choices(vec![id(1)])).unwrap().correct);
    }
}
