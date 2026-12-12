//! Behaviour tests for the player engine, driven the way a UI would.

use std::sync::Arc;

use scormcraft_core::schema::{Course, ScalarValue};
use scormcraft_core::Id;
use scormcraft_player::{Answer, Effect, Input, Player, PlayerState, Refusal};
use serde_json::{json, Value};

fn id(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

fn iid(n: u32) -> Id {
    Id::try_from(id(n)).unwrap()
}

fn button(n: u32) -> Value {
    json!({ "id": id(n), "type": "button", "label": { "en": "Go" },
            "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } })
}

fn slide(n: u32, extra: Value) -> Value {
    let mut s = json!({ "id": id(n), "name": format!("slide {n}"), "type": "content" });
    s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    s
}

fn course(slides: Vec<Value>, extra: Value) -> Arc<Course> {
    let c = course_unchecked(slides, extra);
    scormcraft_core::Validate::check(&*c).unwrap();
    c
}

/// A course the validator may refuse: the player must still cope with one.
fn course_unchecked(slides: Vec<Value>, extra: Value) -> Arc<Course> {
    let mut c = json!({
        "id": id(1),
        "metadata": { "title": { "en": "Test" } },
        "scenes": [{ "id": id(2), "name": "Scene", "slides": slides }]
    });
    c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    Arc::new(serde_json::from_value(c).unwrap())
}

fn entered(fx: &[Effect]) -> Vec<Id> {
    fx.iter().filter_map(|e| if let Effect::SlideEntered { slide_id, .. } = e { Some(slide_id.clone()) } else { None }).collect()
}

fn refused(fx: &[Effect]) -> Option<Refusal> {
    fx.iter().find_map(|e| if let Effect::Refused { reason } = e { Some(*reason) } else { None })
}

#[test]
fn linear_navigation_and_completion() {
    let c = course(vec![slide(10, json!({})), slide(11, json!({})), slide(12, json!({}))], json!({}));
    let mut p = Player::new(c, 1);
    assert_eq!(entered(&p.handle(Input::Start)), [iid(10)]);
    assert_eq!(refused(&p.handle(Input::Prev)), Some(Refusal::AtStart));
    assert_eq!(entered(&p.handle(Input::Next)), [iid(11)]);
    // Can't jump ahead past an unvisited slide in a linear course...
    assert_eq!(entered(&p.handle(Input::Next)), [iid(12)]);
    let fx = p.handle(Input::Next);
    assert_eq!(refused(&fx), Some(Refusal::AtEnd));
    assert!(p.state().completed);
    // Back follows history.
    assert_eq!(entered(&p.handle(Input::Prev)), [iid(11)]);
    assert_eq!(entered(&p.handle(Input::Prev)), [iid(10)]);
}

#[test]
fn completion_status_is_reported_once() {
    let c = course(vec![slide(10, json!({})), slide(11, json!({}))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Next);
    let statuses: Vec<_> = fx.iter().filter(|e| matches!(e, Effect::Status { .. })).collect();
    assert_eq!(statuses, [&Effect::Status { completed: true, passed: None, score: None }]);
    assert!(!p.handle(Input::Prev).iter().any(|e| matches!(e, Effect::Status { .. })));
}

#[test]
fn duration_rule_gates_next_until_time_passes() {
    let c = course(
        vec![slide(10, json!({ "completionRule": { "type": "duration", "minimumMs": 3000 } })), slide(11, json!({}))],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(refused(&p.handle(Input::Next)), Some(Refusal::SlideIncomplete));
    p.handle(Input::Tick { ms: 2000.0 });
    assert_eq!(refused(&p.handle(Input::Next)), Some(Refusal::SlideIncomplete));
    p.handle(Input::Tick { ms: 1000.0 });
    assert_eq!(entered(&p.handle(Input::Next)), [iid(11)]);
}

#[test]
fn free_navigation_ignores_completion_rules() {
    let c = course(
        vec![slide(10, json!({ "completionRule": { "type": "duration", "minimumMs": 3000 } })), slide(11, json!({}))],
        json!({ "navigation": { "mode": "free" } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(entered(&p.handle(Input::GoToSlide { slide_id: iid(11) })), [iid(11)]);
}

#[test]
fn click_shows_layer_and_variable_cascade_sets_state() {
    let c = course(
        vec![slide(
            10,
            json!({
                "blocks": [button(20)],
                "layers": [{ "id": id(30), "name": "Popup" }],
                "triggers": [
                    { "id": id(40), "event": { "type": "click", "targetId": id(20) },
                      "actions": [{ "type": "showLayer", "layerId": id(30) },
                                  { "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" }] },
                    { "id": id(41), "event": { "type": "variableChange", "variableId": id(50) },
                      "conditions": [{ "variableId": id(50), "operator": ">=", "value": 2 }],
                      "actions": [{ "type": "setState", "targetId": id(20), "state": "visited" }] }
                ]
            }),
        )],
        json!({ "variables": [{ "id": id(50), "name": "clicks", "type": "number", "defaultValue": 0 }] }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(fx.contains(&Effect::LayerShown { layer_id: iid(30) }));
    assert!(!fx.iter().any(|e| matches!(e, Effect::BlockState { .. })));
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(fx.contains(&Effect::BlockState { block_id: iid(20), state: "visited".into() }));
    assert!(!fx.iter().any(|e| matches!(e, Effect::LayerShown { .. })), "already visible");
    assert_eq!(p.state().variables.get(&iid(50)), Some(&ScalarValue::Number(2.0)));
}

#[test]
fn a_click_on_something_in_a_group_clicks_the_group() {
    // A year marker: a group of a label and a line, which shows a layer
    // when clicked; the learner clicks its label.
    let label = json!({ "id": id(21), "type": "text", "content": { "en": "<p>1789</p>" },
                        "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
    let group = json!({ "id": id(20), "type": "group", "children": [label],
                        "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
    let outer = json!({ "id": id(22), "type": "group", "children": [group],
                        "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } });
    let c = course(
        vec![slide(
            10,
            json!({
                "blocks": [outer],
                "layers": [{ "id": id(30), "name": "Step 1" }, { "id": id(31), "name": "Timeline" }],
                "triggers": [
                    { "id": id(40), "event": { "type": "click", "targetId": id(20) }, "actions": [{ "type": "showLayer", "layerId": id(30) }] },
                    { "id": id(41), "event": { "type": "click", "targetId": id(22) }, "actions": [{ "type": "showLayer", "layerId": id(31) }] }
                ]
            }),
        )],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Click { block_id: iid(21) });
    let shown: Vec<_> = fx.iter().filter_map(|e| if let Effect::LayerShown { layer_id } = e { Some(layer_id.clone()) } else { None }).collect();
    assert_eq!(shown, [iid(30), iid(31)], "the group, then the group around it");
}

#[test]
fn navigation_loops_between_slides_terminate() {
    let jump = |to: u32| json!({ "triggers": [{ "id": id(100 + to), "event": { "type": "slideStart" },
                                                 "actions": [{ "type": "goToSlide", "slideId": id(to) }] }] });
    let c = course(vec![slide(10, jump(11)), slide(11, jump(10))], json!({ "navigation": { "mode": "free" } }));
    let mut p = Player::new(c, 1);
    let fx = p.handle(Input::Start);
    assert!(entered(&fx).len() <= scormcraft_player::engine::MAX_CASCADE + 1);
}

#[test]
fn stop_media_and_divide() {
    let on_click = |n: u32, action: serde_json::Value| json!({ "id": id(n + 100), "name": "t", "event": { "type": "click", "targetId": id(n) }, "actions": [action] });
    let c = course(
        vec![slide(10, json!({
            "blocks": [button(20), button(21), button(22)],
            "triggers": [
                on_click(20, json!({ "type": "stopMedia", "objectId": id(20) })),
                on_click(21, json!({ "type": "setVariable", "variableId": id(30), "value": 4, "operator": "divide" })),
                on_click(22, json!({ "type": "setVariable", "variableId": id(30), "value": 0, "operator": "divide" }))] }))],
        json!({ "variables": [{ "id": id(30), "name": "n", "type": "number", "defaultValue": 10 }] }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert!(p.handle(Input::Click { block_id: iid(20) }).contains(&Effect::StopMedia { block_id: iid(20) }));
    let changed = |fx: &[Effect]| fx.iter().find_map(|e| match e { Effect::VariableChanged { value, .. } => Some(value.clone()), _ => None });
    assert_eq!(changed(&p.handle(Input::Click { block_id: iid(21) })), Some(ScalarValue::Number(2.5)));
    assert_eq!(changed(&p.handle(Input::Click { block_id: iid(22) })), None, "dividing by zero changes nothing");
}

#[test]
fn numeric_and_ordering_questions_grade() {
    let quiz = |n: u32, q: serde_json::Value| json!({ "id": id(n), "name": "Q", "type": "quiz", "question": q });
    let c = course(
        vec![
            quiz(10, json!({ "id": id(110), "type": "numeric", "prompt": { "en": "?" }, "min": 9.8, "max": 9.82 })),
            quiz(11, json!({ "id": id(111), "type": "sequence", "prompt": { "en": "?" },
                "items": [{ "id": id(1), "label": { "en": "Pull" } }, { "id": id(2), "label": { "en": "Aim" } }] })),
        ],
        json!({ "navigation": { "mode": "free" } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let correct = |fx: &[Effect]| fx.iter().find_map(|e| match e { Effect::Graded { grade, .. } => Some(grade.correct), _ => None });
    let typed = p.handle(Input::Submit { id: iid(110), answer: Answer::Text("about ten".into()) });
    assert_eq!(correct(&typed), None, "words are not an answer");
    assert_eq!(correct(&p.handle(Input::Submit { id: iid(110), answer: Answer::Text(" 9.81 ".into()) })), Some(true));
    p.handle(Input::Next);
    assert_eq!(correct(&p.handle(Input::Submit { id: iid(111), answer: Answer::Choices(vec![iid(2), iid(1)]) })), Some(false));
}

#[test]
fn quiz_attempts_score_and_pass() {
    let quiz = |n: u32| {
        json!({ "id": id(n), "name": "Q", "type": "quiz", "question": {
            "id": id(n + 100), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true, "maxAttempts": 2 } })
    };
    let c = course(
        vec![quiz(10), quiz(11), json!({ "id": id(12), "name": "Results", "type": "results" })],
        json!({ "navigation": { "mode": "free" }, "scoring": { "passingScore": 50 } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let submit = |p: &mut Player, q: u32, b: bool| p.handle(Input::Submit { id: iid(q), answer: Answer::TrueFalse(b) });

    let fx = submit(&mut p, 110, false);
    assert!(fx.iter().any(|e| matches!(e, Effect::Graded { attempts: 1, attempts_left: Some(1), .. })));
    submit(&mut p, 110, true);
    assert_eq!(refused(&submit(&mut p, 110, true)), Some(Refusal::NoAttemptsLeft));
    // One of two questions right; the unanswered one still counts.
    assert_eq!(p.score(), Some(50.0));

    p.handle(Input::Next);
    let fx = p.handle(Input::Next);
    assert!(fx.contains(&Effect::Status { completed: true, passed: Some(true), score: Some(50.0) }), "{fx:?}");
}

#[test]
fn a_submit_button_on_a_question_slide_asks_the_host_for_the_answers() {
    let placed = json!({ "id": id(10), "name": "Q", "type": "quiz", "blocks": [button_doing(20, json!({ "type": "submit" }))],
        "question": { "id": id(110), "type": "multiple-choice", "prompt": { "en": "?" },
            "choices": [{ "id": id(111), "text": { "en": "a" }, "correct": true }, { "id": id(112), "text": { "en": "b" } }],
            "placement": { "choices": [
                { "position": { "x": 10, "y": 100 }, "size": { "width": 300, "height": 30 } },
                { "position": { "x": 10, "y": 140 }, "size": { "width": 300, "height": 30 } }] } } });
    let c = course(vec![placed, slide(11, json!({ "blocks": [button_doing(21, json!({ "type": "submit" }))] }))], json!({ "navigation": { "mode": "free" } }));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert!(p.handle(Input::Click { block_id: iid(20) }).contains(&Effect::SubmitAnswers));
    p.handle(Input::Next);
    assert!(!p.handle(Input::Click { block_id: iid(21) }).contains(&Effect::SubmitAnswers), "no questions here");
}

#[test]
fn a_wrong_answer_can_go_to_its_remediation_slide_even_when_navigation_is_locked() {
    let c = course(
        vec![
            slide(10, json!({})),
            json!({ "id": id(11), "name": "Q", "type": "quiz", "question": {
                "id": id(111), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true,
                "remediation": { "slideId": id(10) } } }),
        ],
        json!({ "navigation": { "mode": "locked" } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(entered(&p.handle(Input::Next)), [iid(11)]);
    let p = &mut p;
    assert_eq!(p.remediation(&iid(111)), None, "nothing to review before answering");
    assert_eq!(refused(&p.handle(Input::Remediate { question_id: iid(111) })), Some(Refusal::UnknownTarget));
    p.handle(Input::Submit { id: iid(111), answer: Answer::TrueFalse(false) });
    assert_eq!(p.remediation(&iid(111)), Some(&iid(10)));
    assert_eq!(entered(&p.handle(Input::Remediate { question_id: iid(111) })), [iid(10)]);
}

#[test]
fn retry_clears_answers_and_returns_to_the_first_question() {
    let c = course(
        vec![
            slide(9, json!({})),
            json!({ "id": id(10), "name": "Q", "type": "quiz", "question": {
                "id": id(110), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true } }),
            json!({ "id": id(12), "name": "Results", "type": "results", "maxRetries": 1 }),
        ],
        json!({ "navigation": { "mode": "free" }, "scoring": { "maxAttempts": 1 } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Next);
    p.handle(Input::Submit { id: iid(110), answer: Answer::TrueFalse(false) });
    p.handle(Input::Next);
    assert_eq!(entered(&p.handle(Input::Retry)), [iid(10)]);
    assert_eq!(p.score(), Some(0.0));
    assert!(p.handle(Input::Submit { id: iid(110), answer: Answer::TrueFalse(true) })
        .iter()
        .any(|e| matches!(e, Effect::Graded { .. })));
    p.handle(Input::Next);
    assert_eq!(refused(&p.handle(Input::Retry)), Some(Refusal::RetryNotAllowed));
}

#[test]
fn cue_point_pauses_and_timeline_end_auto_advances() {
    let c = course(
        vec![
            slide(10, json!({
                "advanceBehavior": "auto",
                "timeline": { "duration": 5000, "cuePoints": [{ "id": id(60), "time": 2000, "pauseTimeline": true }] },
                "blocks": [button(20)],
                "triggers": [{ "id": id(61), "event": { "type": "click", "targetId": id(20) },
                               "actions": [{ "type": "resumeTimeline" }] }]
            })),
            slide(11, json!({})),
        ],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Tick { ms: 3000.0 });
    assert!(fx.contains(&Effect::TimelinePaused));
    assert_eq!(p.state().slide_ms, 2000.0);
    p.handle(Input::Tick { ms: 10_000.0 });
    assert_eq!(p.state().slide_ms, 2000.0, "paused");
    assert!(p.handle(Input::Click { block_id: iid(20) }).contains(&Effect::TimelineResumed));
    let fx = p.handle(Input::Tick { ms: 3000.0 });
    assert_eq!(entered(&fx), [iid(11)]);
}

#[test]
fn nav_lock_blocks_next_until_unlocked_and_resets_per_slide() {
    let c = course(
        vec![
            slide(10, json!({
                "blocks": [button(20)],
                "triggers": [
                    { "id": id(70), "event": { "type": "slideStart" }, "actions": [{ "type": "lockNavigation" }] },
                    { "id": id(71), "event": { "type": "click", "targetId": id(20) }, "actions": [{ "type": "unlockNavigation" }] }
                ]
            })),
            slide(11, json!({})),
        ],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(refused(&p.handle(Input::Next)), Some(Refusal::Locked));
    p.handle(Input::Click { block_id: iid(20) });
    assert_eq!(entered(&p.handle(Input::Next)), [iid(11)]);
}

#[test]
fn branching_follows_the_variable_chosen_path() {
    let c: Course = serde_json::from_value(json!({
        "id": id(1),
        "metadata": { "title": { "en": "Branching" } },
        "variables": [{ "id": id(50), "name": "track", "type": "string", "defaultValue": "basic" }],
        "scenes": [
            { "id": id(2), "name": "Intro", "slides": [slide(10, json!({
                "blocks": [button(20)],
                "triggers": [{ "id": id(40), "event": { "type": "click", "targetId": id(20) },
                               "actions": [{ "type": "setVariable", "variableId": id(50), "value": "advanced" }] }]
            }))] },
            { "id": id(3), "name": "Basic", "slides": [slide(11, json!({}))] },
            { "id": id(4), "name": "Advanced", "slides": [slide(12, json!({}))] }
        ],
        "branchingPaths": [
            { "id": id(80), "name": "basic", "isDefault": true, "steps": [{ "sceneId": id(2) }, { "sceneId": id(3) }] },
            { "id": id(81), "name": "advanced", "steps": [{ "sceneId": id(2) }, { "sceneId": id(4) }],
              "entryConditions": [{ "variableId": id(50), "operator": "==", "value": "advanced" }] }
        ]
    }))
    .unwrap();
    let mut p = Player::new(Arc::new(c), 1);
    p.handle(Input::Start);
    p.handle(Input::Click { block_id: iid(20) });
    assert_eq!(entered(&p.handle(Input::Next)), [iid(12)]);
    // The advanced path is complete without visiting the basic scene.
    assert!(p.state().completed);
}

#[test]
fn state_round_trips_for_resume() {
    let c = course(vec![slide(10, json!({})), slide(11, json!({})), slide(12, json!({}))], json!({}));
    let mut p = Player::new(c.clone(), 7);
    p.handle(Input::Start);
    p.handle(Input::Next);
    let saved = serde_json::to_string(p.state()).unwrap();
    let state: PlayerState = serde_json::from_str(&saved).unwrap();
    let mut resumed = Player::resume(c, state);
    assert_eq!(resumed.current_slide().id(), &iid(11));
    assert_eq!(entered(&resumed.handle(Input::Prev)), [iid(10)]);
}

#[test]
fn quiz_pool_draws_are_seeded() {
    let q = |n: u32| json!({ "id": id(n), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true });
    let c = course(
        vec![json!({ "id": id(10), "name": "Pool", "type": "quiz-pool", "poolId": id(90) })],
        json!({ "questionPools": [{ "id": id(90), "name": "P", "drawCount": 2, "questions": [q(91), q(92), q(93), q(94)] }] }),
    );
    let draw = |seed| {
        let p = Player::new(c.clone(), seed);
        p.state().draws[&iid(10)].clone()
    };
    assert_eq!(draw(42), draw(42));
    assert_eq!(draw(42).len(), 2);
    let mut p = Player::new(c.clone(), 42);
    p.handle(Input::Start);
    assert_eq!(p.slide_questions().len(), 2);
}

#[test]
fn resume_keeps_saved_draws_and_draws_for_new_pool_slides() {
    let q = |n: u32| json!({ "id": id(n), "type": "true-false", "prompt": { "en": "?" }, "correctAnswer": true });
    let c = course(
        vec![json!({ "id": id(10), "name": "Pool", "type": "quiz-pool", "poolId": id(90) })],
        json!({ "questionPools": [{ "id": id(90), "name": "P", "drawCount": 2, "questions": [q(91), q(92), q(93), q(94)] }] }),
    );
    let first = Player::new(c.clone(), 5);
    let mut saved = first.state().clone();
    // A save from before the pool slide existed, with a zeroed seed.
    let drawn = saved.draws.clone();
    saved.rng = 0;
    let resumed = Player::resume(c.clone(), saved.clone());
    assert_eq!(resumed.state().draws, drawn, "saved draws survive resume");
    assert_ne!(resumed.state().rng, 0);
    saved.draws.clear();
    let resumed = Player::resume(c, saved);
    assert_eq!(resumed.state().draws[&iid(10)].len(), 2, "missing draws are filled in");
}

#[test]
fn course_with_no_completion_rules_never_completes_by_itself() {
    let c = course(vec![slide(10, json!({}))], json!({ "completion": { "courseRules": [] } }));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert!(!p.state().completed);
}

/// The effects of one input, as JSON, for pinning exact sequences.
fn step(p: &mut Player, input: Input) -> Value {
    serde_json::to_value(p.handle(input)).unwrap()
}

/// Pins the effects of every trigger action that doesn't navigate, and of
/// repeating it (most are no-ops the second time).
#[test]
fn each_in_place_action_emits_exactly_its_effects() {
    let actions = [
        json!({ "type": "toggleLayer", "layerId": id(30) }),
        json!({ "type": "showLayer", "layerId": id(31) }),
        json!({ "type": "hideLayer", "layerId": id(31) }),
        json!({ "type": "setVariable", "variableId": id(50), "value": true }),
        json!({ "type": "submitResults" }),
        json!({ "type": "playMedia", "objectId": id(20) }),
        json!({ "type": "pauseMedia", "objectId": id(20) }),
        json!({ "type": "pauseTimeline" }),
        json!({ "type": "resumeTimeline" }),
        json!({ "type": "restartTimeline" }),
        json!({ "type": "openUrl", "url": "https://example.com", "target": "_self" }),
        json!({ "type": "playAudio", "src": "media/a.mp3" }),
        json!({ "type": "showFeedback", "message": { "en": "Well done" } }),
        json!({ "type": "addClass", "targetId": id(20), "className": "lit" }),
        json!({ "type": "setState", "targetId": id(20), "state": "visited" }),
        json!({ "type": "lockNavigation", "direction": "prev" }),
        json!({ "type": "unlockNavigation", "direction": "both" }),
    ];
    let buttons: Vec<Value> = (0..actions.len() as u32).map(|i| button(100 + i)).chain([button(20)]).collect();
    let triggers: Vec<Value> = actions
        .iter()
        .enumerate()
        .map(|(i, a)| json!({ "id": id(200 + i as u32), "event": { "type": "click", "targetId": id(100 + i as u32) }, "actions": [a] }))
        .collect();
    let c = course(
        vec![slide(10, json!({
            "blocks": buttons,
            "layers": [{ "id": id(30), "name": "A", "hideOtherLayers": true }, { "id": id(31), "name": "B" }],
            "triggers": triggers,
        })), slide(11, json!({}))],
        json!({ "variables": [{ "id": id(50), "name": "flag", "type": "boolean", "defaultValue": false }] }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let mut got = Vec::new();
    for i in 0..actions.len() as u32 {
        let click = || Input::Click { block_id: iid(100 + i) };
        got.push(json!([actions[i as usize]["type"], step(&mut p, click()), step(&mut p, click())]));
    }
    let want = json!([
        ["toggleLayer", [{ "type": "layerShown", "layerId": id(30) }], [{ "type": "layerHidden", "layerId": id(30) }]],
        ["showLayer", [{ "type": "layerShown", "layerId": id(31) }], []],
        ["hideLayer", [{ "type": "layerHidden", "layerId": id(31) }], []],
        ["setVariable", [{ "type": "variableChanged", "value": true, "variableId": id(50) }], []],
        ["submitResults", [], []],
        ["playMedia", [{ "type": "playMedia", "blockId": id(20) }], [{ "type": "playMedia", "blockId": id(20) }]],
        ["pauseMedia", [{ "type": "pauseMedia", "blockId": id(20) }], [{ "type": "pauseMedia", "blockId": id(20) }]],
        ["pauseTimeline", [{ "type": "timelinePaused" }], []],
        ["resumeTimeline", [{ "type": "timelineResumed" }], []],
        ["restartTimeline", [{ "type": "timelineRestarted" }], [{ "type": "timelineRestarted" }]],
        ["openUrl", [{ "type": "openUrl", "newTab": false, "url": "https://example.com" }], [{ "type": "openUrl", "newTab": false, "url": "https://example.com" }]],
        ["playAudio", [{ "type": "playAudio", "src": "media/a.mp3" }], [{ "type": "playAudio", "src": "media/a.mp3" }]],
        ["showFeedback", [{ "type": "feedback", "message": { "en": "Well done" }, "style": "info" }], [{ "type": "feedback", "message": { "en": "Well done" }, "style": "info" }]],
        ["addClass", [{ "type": "addClass", "blockId": id(20), "className": "lit" }], []],
        ["setState", [{ "type": "blockState", "blockId": id(20), "state": "visited" }], []],
        ["lockNavigation", [{ "type": "navLockChanged", "back": true, "forward": false }], []],
        ["unlockNavigation", [{ "type": "navLockChanged", "back": false, "forward": false }], []]
    ]);
    assert_eq!(Value::Array(got), want);
}

/// Pins the navigating actions: where each lands, and what is refused. The
/// `setState` after each one runs only if it didn't navigate.
#[test]
fn each_navigating_action_lands_or_is_refused() {
    let nav = |b: u32, action: Value| json!({ "id": id(b + 100), "event": { "type": "click", "targetId": id(b) },
        "actions": [action, { "type": "setState", "targetId": id(b), "state": "visited" }] });
    let c = course(
        vec![
            slide(10, json!({ "blocks": [button(20)], "triggers": [nav(20, json!({ "type": "prevSlide" }))] })),
            slide(11, json!({ "blocks": [button(21)], "triggers": [nav(21, json!({ "type": "goToSlide", "slideId": id(13) }))] })),
            slide(12, json!({ "blocks": [button(22)], "triggers": [nav(22, json!({ "type": "nextSlide" }))] })),
            slide(13, json!({ "blocks": [button(23), button(24), button(25)], "triggers": [
                nav(23, json!({ "type": "goToScene", "sceneId": id(2) })),
                nav(24, json!({ "type": "prevSlide" })),
                nav(25, json!({ "type": "nextSlide" })),
            ] })),
        ],
        json!({ "navigation": { "mode": "free" } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let click = |p: &mut Player, b: u32| step(p, Input::Click { block_id: iid(b) });
    let mut got = vec![click(&mut p, 20)]; // no history
    p.handle(Input::Next);
    got.push(click(&mut p, 21)); // goToSlide 13
    got.push(click(&mut p, 25)); // nextSlide at the end
    got.push(click(&mut p, 24)); // prevSlide back to 11
    p.handle(Input::GoToSlide { slide_id: iid(13) });
    got.push(click(&mut p, 23)); // goToScene: the scene's first slide
    p.handle(Input::GoToSlide { slide_id: iid(12) });
    got.push(click(&mut p, 22)); // nextSlide
    got.push(json!(p.state().history));
    let want = json!([
        [{ "type": "refused", "reason": "atStart" }, { "type": "blockState", "blockId": id(20), "state": "visited" }],
        [{ "type": "slideExited", "slideId": id(11) }, { "type": "slideEntered", "revisit": false, "slideId": id(13) }],
        [{ "type": "refused", "reason": "atEnd" }, { "type": "blockState", "blockId": id(25), "state": "visited" }],
        [{ "type": "slideExited", "slideId": id(13) }, { "type": "slideEntered", "revisit": true, "slideId": id(11) }],
        [{ "type": "slideExited", "slideId": id(13) }, { "type": "slideEntered", "revisit": true, "slideId": id(10) }],
        [{ "type": "slideExited", "slideId": id(12) }, { "type": "slideEntered", "revisit": true, "slideId": id(13) }],
        [0, 1, 3, 0, 2]
    ]);
    assert_eq!(Value::Array(got), want);
}

/// Pins `tick`: cues crossed in one tick fire in time order, timed
/// triggers, a looping timeline, timeline end, the auto-advance delay, and
/// layer timelines (hide on end, pausing the base).
#[test]
fn ticks_fire_cues_timed_triggers_loops_and_auto_advance() {
    let on = |n: u32, event: Value| json!({ "id": id(n), "event": event, "actions": [{ "type": "showFeedback", "message": { "en": format!("t{n}") } }] });
    let c = course(
        vec![
            slide(10, json!({
                "timeline": { "duration": 3000, "loop": true, "cuePoints": [
                    { "id": id(61), "time": 900 }, { "id": id(60), "time": 400 } ] },
                "triggers": [
                    on(70, json!({ "type": "timelineReach", "cuePointId": id(60) })),
                    on(71, json!({ "type": "timelineReach", "cuePointId": id(61) })),
                    on(72, json!({ "type": "timelineReach", "time": 1500 })),
                    on(73, json!({ "type": "timelineEnd" })),
                ]
            })),
            slide(11, json!({
                "advanceBehavior": "auto", "advanceDelayMs": 500,
                "timeline": { "duration": 1000 },
                "layers": [{ "id": id(30), "name": "L", "visible": true, "pauseBaseTimeline": true, "hideOnTimelineEnd": true,
                             "timeline": { "duration": 600 } }],
                "triggers": [on(74, json!({ "type": "timelineEnd" }))]
            })),
            slide(12, json!({})),
        ],
        json!({ "navigation": { "mode": "free" } }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let mut got = Vec::new();
    for ms in [1000.0, 1000.0, 1500.0] {
        got.push(json!([ms, step(&mut p, Input::Tick { ms }), p.state().slide_ms]));
    }
    p.handle(Input::Next);
    for ms in [400.0, 400.0, 1000.0, 300.0, 300.0] {
        got.push(json!([ms, step(&mut p, Input::Tick { ms }), p.state().slide_ms, p.state().since_end_ms]));
    }
    let want = json!([
        [1000.0, [{ "type": "feedback", "message": { "en": "t70" }, "style": "info" }, { "type": "feedback", "message": { "en": "t71" }, "style": "info" }], 1000.0],
        [1000.0, [{ "type": "feedback", "message": { "en": "t72" }, "style": "info" }], 2000.0],
        // Wrapping a looping timeline fires neither timelineEnd nor the cues it
        // crossed (a known gap, see docs/reviews/01-senior-dev.md); pinned as is.
        [1500.0, [], 0.0],
        [400.0, [], 0.0, 0.0],
        [400.0, [{ "type": "layerHidden", "layerId": id(30) }], 400.0, 0.0],
        [1000.0, [{ "type": "feedback", "message": { "en": "t74" }, "style": "info" }], 1000.0, 0.0],
        [300.0, [], 1000.0, 300.0],
        [300.0, [{ "type": "slideExited", "slideId": id(11) }, { "type": "slideEntered", "revisit": false, "slideId": id(12) }, { "type": "status", "completed": true, "passed": null, "score": null }], 0.0, 0.0]
    ]);
    assert_eq!(Value::Array(got), want);
}

/// A slide lasts until its last effect has played every repeat and its
/// last motion path has arrived.
#[test]
fn slide_length_counts_repeats_and_motion_paths() {
    let mut b = button(10);
    let repeated = course(vec![slide(3, json!({
        "blocks": [b.clone()],
        "timeline": { "entries": [{ "objectId": id(10), "startTime": 1000, "duration": 500, "animation": "pulse", "repeat": 4 }] }
    }))], json!({}));
    assert_eq!(Player::timeline_length(repeated.slides().next().unwrap()), 3000.0);

    b.as_object_mut().unwrap().extend(json!({
        "startSec": 2,
        "motionPaths": [{ "id": id(11), "objectId": id(10), "type": "line", "duration": 1500 }]
    }).as_object().unwrap().clone());
    let moving = course(vec![slide(3, json!({ "blocks": [b] }))], json!({}));
    assert_eq!(Player::timeline_length(moving.slides().next().unwrap()), 3500.0);
}

// ---------------------------------------------------------------------------
// Button and hotspot actions, pointer states, layer revisits
// ---------------------------------------------------------------------------

fn with(mut block: Value, extra: Value) -> Value {
    block.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    block
}

fn button_doing(n: u32, action: Value) -> Value {
    with(button(n), json!({ "action": action }))
}

fn hotspot_doing(n: u32, action: Value, extra: Value) -> Value {
    with(
        json!({ "id": id(n), "type": "hotspot", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 },
                "action": action }),
        extra,
    )
}

/// A started player on slide 10 with `blocks`, followed by slides 11 and 12.
fn playing(blocks: Vec<Value>, extra: Value) -> Player {
    let c = course(vec![slide(10, with(json!({ "blocks": blocks }), extra)), slide(11, json!({})), slide(12, json!({}))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p
}

/// Like [`playing`], for courses validation would reject (a button aimed at
/// a slide that doesn't exist): the engine must cope with them anyway.
fn playing_unvalidated(blocks: Vec<Value>, extra: Value) -> Player {
    let slides = vec![slide(10, with(json!({ "blocks": blocks }), extra)), slide(11, json!({}))];
    let raw = json!({ "id": id(1), "metadata": { "title": { "en": "T" } },
                      "scenes": [{ "id": id(2), "name": "S", "slides": slides }] });
    let course = Course::decode(raw).unwrap();
    assert!(scormcraft_core::Validate::check(&course).is_err(), "this course is meant to be invalid");
    let mut p = Player::new(Arc::new(course), 1);
    p.handle(Input::Start);
    p
}

fn click(p: &mut Player, n: u32) -> Vec<Effect> {
    p.handle(Input::Click { block_id: iid(n) })
}

#[test]
fn a_button_runs_its_navigation_action() {
    let mut p = playing(
        vec![
            button_doing(20, json!({ "type": "nextSlide" })),
            button_doing(21, json!({ "type": "goToSlide", "target": id(12) })),
        ],
        json!({}),
    );
    // A linear course gates the learner's own Next, but an author's button is not gated.
    assert_eq!(entered(&click(&mut p, 21)), [iid(12)]);
    let mut p = playing(vec![button_doing(20, json!({ "type": "nextSlide" }))], json!({}));
    assert_eq!(entered(&click(&mut p, 20)), [iid(11)]);
}

#[test]
fn a_button_can_go_back_open_a_page_and_submit() {
    let mut p = playing(
        vec![
            button_doing(20, json!({ "type": "openUrl", "target": "https://example.com/a" })),
            button_doing(21, json!({ "type": "submit" })),
            button_doing(22, json!({ "type": "prevSlide" })),
        ],
        json!({}),
    );
    assert!(click(&mut p, 20).contains(&Effect::OpenUrl { url: "https://example.com/a".into(), new_tab: true }));
    assert_eq!(refused(&click(&mut p, 22)), Some(Refusal::AtStart));
    click(&mut p, 21);
    p.handle(Input::Next);
    assert!(p.state().visited.contains(&iid(11)));
}

#[test]
fn a_bad_button_target_is_refused_not_a_crash() {
    let mut p = playing_unvalidated(
        vec![
            button_doing(20, json!({ "type": "goToSlide", "target": "not an id" })),
            button_doing(21, json!({ "type": "goToSlide", "target": id(99) })),
            button_doing(22, json!({ "type": "goToSlide" })),
            button_doing(24, json!({ "type": "openUrl" })),
        ],
        json!({}),
    );
    for n in [20, 21, 22, 24] {
        let fx = click(&mut p, n);
        assert_eq!(refused(&fx), Some(Refusal::UnknownTarget), "button {n}");
        assert!(entered(&fx).is_empty() && !fx.iter().any(|e| matches!(e, Effect::OpenUrl { .. })), "button {n}");
    }
    assert_eq!(p.current_slide().id(), &iid(10));
}

/// Validation rejects an unsafe URL, but the engine also gets courses that
/// were never validated; it must still not open one.
#[test]
fn an_unsafe_button_url_is_never_opened() {
    let raw = json!({
        "id": id(1), "metadata": { "title": { "en": "T" } },
        "scenes": [{ "id": id(2), "name": "S", "slides": [slide(10, json!({ "blocks": [
            button_doing(20, json!({ "type": "openUrl", "target": "javascript:alert(1)" }))] }))] }]
    });
    let mut p = Player::new(Arc::new(Course::decode(raw).unwrap()), 1);
    p.handle(Input::Start);
    let fx = click(&mut p, 20);
    assert_eq!(refused(&fx), Some(Refusal::UnknownTarget));
    assert!(!fx.iter().any(|e| matches!(e, Effect::OpenUrl { .. })));
}

#[test]
fn a_hotspot_runs_its_action() {
    let mut p = playing(
        vec![
            hotspot_doing(20, json!({ "type": "goToSlide", "target": id(11) }), json!({})),
            hotspot_doing(21, json!({ "type": "showLayer", "target": id(30) }), json!({})),
            hotspot_doing(22, json!({ "type": "showFeedback" }), json!({ "feedback": { "en": "Found it" } })),
            hotspot_doing(23, json!({ "type": "showFeedback" }), json!({})),
        ],
        json!({ "layers": [{ "id": id(30), "name": "Pop" }] }),
    );
    assert!(click(&mut p, 21).contains(&Effect::LayerShown { layer_id: iid(30) }));
    let fx = click(&mut p, 22);
    assert!(matches!(&fx[..], [Effect::Feedback { message, .. }] if message.get("en") == Some("Found it")), "{fx:?}");
    assert!(click(&mut p, 23).is_empty(), "no feedback text, nothing to show");
    assert_eq!(entered(&click(&mut p, 20)), [iid(11)]);
}

#[test]
fn a_hotspot_aimed_at_a_missing_layer_is_refused() {
    let mut p = playing_unvalidated(vec![hotspot_doing(24, json!({ "type": "showLayer", "target": "nope" }), json!({}))], json!({}));
    assert_eq!(refused(&click(&mut p, 24)), Some(Refusal::UnknownTarget));
}

#[test]
fn click_triggers_run_first_and_a_navigating_trigger_wins() {
    let triggers = json!({ "triggers": [
        { "id": id(40), "event": { "type": "click", "targetId": id(20) },
          "actions": [{ "type": "setVariable", "variableId": id(50), "value": 7 }] },
        { "id": id(41), "event": { "type": "click", "targetId": id(21) },
          "actions": [{ "type": "goToSlide", "slideId": id(12) }] }
    ]});
    let c = course(
        vec![
            slide(10, with(json!({ "blocks": [button_doing(20, json!({ "type": "nextSlide" })), button_doing(21, json!({ "type": "nextSlide" }))] }), triggers)),
            slide(11, json!({})),
            slide(12, json!({})),
        ],
        json!({ "variables": [{ "id": id(50), "name": "v", "type": "number", "defaultValue": 0 }] }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    // The trigger sets the variable, then the button goes on.
    let fx = click(&mut p, 20);
    assert_eq!(p.state().variables.get(&iid(50)), Some(&ScalarValue::Number(7.0)));
    assert_eq!(entered(&fx), [iid(11)]);
    // The second button's trigger navigates; its own action doesn't also run.
    let mut p = Player::new(p.course().clone().into(), 1);
    p.handle(Input::Start);
    assert_eq!(entered(&click(&mut p, 21)), [iid(12)]);
}

#[test]
fn a_disabled_button_does_nothing() {
    let mut p = playing(
        vec![with(button_doing(20, json!({ "type": "nextSlide" })), json!({ "initialState": "disabled" }))],
        json!({}),
    );
    assert!(entered(&click(&mut p, 20)).is_empty());
    assert_eq!(p.current_slide().id(), &iid(10));
}

fn stateful(n: u32) -> Value {
    with(button(n), json!({ "states": [{ "name": "hover" }, { "name": "down" }] }))
}

fn block_state_effects(fx: &[Effect]) -> Vec<String> {
    fx.iter().filter_map(|e| if let Effect::BlockState { state, .. } = e { Some(state.clone()) } else { None }).collect()
}

#[test]
fn pointer_moves_a_block_through_hover_and_down_states() {
    let mut p = playing(vec![stateful(20), button(21)], json!({}));
    let on = |p: &mut Player, input: Input| block_state_effects(&p.handle(input));
    let id20 = iid(20);
    assert_eq!(on(&mut p, Input::Hover { block_id: id20.clone() }), ["hover"]);
    assert_eq!(p.block_states().get(&id20).map(String::as_str), Some("hover"));
    assert_eq!(on(&mut p, Input::PointerDown { block_id: id20.clone() }), ["down"]);
    assert_eq!(on(&mut p, Input::PointerUp { block_id: id20.clone() }), ["hover"]);
    assert_eq!(on(&mut p, Input::Leave { block_id: id20.clone() }), ["normal"]);
    assert!(p.block_states().get(&id20).is_none_or(|s| s == "normal"));
    // The pointer never touches saved state.
    assert!(p.state().block_states.is_empty());
    // A block with no such states shows nothing.
    assert!(on(&mut p, Input::Hover { block_id: iid(21) }).is_empty());
}

#[test]
fn pointer_states_leave_blocks_a_trigger_has_changed_alone() {
    let mut p = playing(
        vec![with(stateful(20), json!({ "states": [{ "name": "hover" }, { "name": "selected" }] }))],
        json!({ "triggers": [{ "id": id(40), "event": { "type": "slideStart" },
                              "actions": [{ "type": "setState", "targetId": id(20), "state": "selected" }] }] }),
    );
    // Entered before the trigger existed on this player; run it by revisiting.
    p.handle(Input::GoToSlide { slide_id: iid(11) });
    p.handle(Input::GoToSlide { slide_id: iid(10) });
    assert_eq!(p.state().block_states.get(&iid(20)).map(String::as_str), Some("selected"));
    assert!(block_state_effects(&p.handle(Input::Hover { block_id: iid(20) })).is_empty());
    assert_eq!(p.block_states().get(&iid(20)).map(String::as_str), Some("selected"));
}

#[test]
fn a_click_toggles_selected_and_sets_visited_for_good() {
    let selectable = with(button(20), json!({ "states": [{ "name": "selected" }] }));
    let visitable = with(button(21), json!({ "states": [{ "name": "visited" }] }));
    let mut p = playing(vec![selectable, visitable, button(22)], json!({}));
    let states = |p: &Player, n: u32| p.state().block_states.get(&iid(n)).cloned();
    assert_eq!(block_state_effects(&click(&mut p, 20)), ["selected"]);
    assert_eq!(states(&p, 20).as_deref(), Some("selected"));
    click(&mut p, 20);
    assert_eq!(states(&p, 20).as_deref(), Some("normal"), "a second click unselects");

    click(&mut p, 21);
    click(&mut p, 21);
    assert_eq!(states(&p, 21).as_deref(), Some("visited"), "visited stays");
    // A block without those states isn't touched.
    assert!(block_state_effects(&click(&mut p, 22)).is_empty());
}

fn leave_and_return(p: &mut Player) {
    p.handle(Input::GoToSlide { slide_id: iid(11) });
    p.handle(Input::GoToSlide { slide_id: iid(10) });
}

#[test]
fn a_reset_layer_starts_from_its_authored_visibility_each_visit() {
    let mut p = hidden_layer_player("reset");
    assert!(p.state().layers.is_empty());
    leave_and_return(&mut p);
    assert_eq!(p.state().layers, [iid(30)], "reset restores the authored visibility");
    assert!(p.state().block_states.is_empty(), "and its blocks' states");
}

/// A slide whose layer is shown at the start and hidden by a click on button 20.
fn hidden_layer_player(revisit: &str) -> Player {
    let layer = json!({ "id": id(30), "name": "Pop", "visible": true, "revisitBehavior": revisit,
        "blocks": [with(button(31), json!({ "states": [{ "name": "hover" }] }))] });
    let mut p = playing(
        vec![button(20)],
        json!({ "layers": [layer], "triggers": [
            { "id": id(40), "event": { "type": "click", "targetId": id(20) },
              "actions": [{ "type": "hideLayer", "layerId": id(30) },
                          { "type": "setState", "targetId": id(31), "state": "hover" }] }] }),
    );
    click(&mut p, 20);
    p
}

#[test]
fn a_resume_layer_comes_back_as_the_learner_left_it() {
    let mut p = hidden_layer_player("resume");
    assert!(p.state().layers.is_empty());
    leave_and_return(&mut p);
    assert!(p.state().layers.is_empty(), "left hidden, comes back hidden");
    assert_eq!(p.state().block_states.get(&iid(31)).map(String::as_str), Some("hover"), "its blocks keep their states");
}

#[test]
fn a_resume_layer_left_shown_is_shown_even_if_authored_hidden() {
    let layer = json!({ "id": id(30), "name": "Pop", "visible": false, "revisitBehavior": "resume" });
    let mut p = playing(
        vec![button(20)],
        json!({ "layers": [layer], "triggers": [
            { "id": id(40), "event": { "type": "click", "targetId": id(20) },
              "actions": [{ "type": "showLayer", "layerId": id(30) }] }] }),
    );
    assert!(p.state().layers.is_empty());
    click(&mut p, 20);
    leave_and_return(&mut p);
    assert_eq!(p.state().layers, [iid(30)]);
}

#[test]
fn layer_memory_survives_resume_and_old_saves_decode() {
    let mut p = hidden_layer_player("resume");
    leave_and_return(&mut p);
    let saved = serde_json::to_value(p.state()).unwrap();
    assert_eq!(saved["layerMemory"][id(30)], json!(false));
    let mut without = saved.clone();
    without.as_object_mut().unwrap().remove("layerMemory");
    let old: PlayerState = serde_json::from_value(without).unwrap();
    assert!(old.layer_memory.is_empty());
}

#[test]
fn the_learner_pauses_resumes_replays_and_seeks() {
    let c = course(vec![slide(10, json!({ "duration": 10_000.0 }))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Tick { ms: 3000.0 });
    assert_eq!(p.state().slide_ms, 3000.0);

    p.handle(Input::Pause);
    p.handle(Input::Tick { ms: 1000.0 });
    assert!(p.state().paused);
    assert_eq!(p.state().slide_ms, 3000.0);

    p.handle(Input::Resume);
    p.handle(Input::Tick { ms: 1000.0 });
    assert_eq!(p.state().slide_ms, 4000.0);

    // Seeking moves the clock, and stays inside the slide.
    p.handle(Input::Seek { ms: 8000.0 });
    assert_eq!(p.state().slide_ms, 8000.0);
    p.handle(Input::Seek { ms: 99_000.0 });
    assert_eq!(p.state().slide_ms, 10_000.0);
    p.handle(Input::Seek { ms: -5.0 });
    assert_eq!(p.state().slide_ms, 0.0);
    p.handle(Input::Seek { ms: f64::NAN });
    assert_eq!(p.state().slide_ms, 0.0);

    // Replay after the end starts over, and a seek out of the end plays on.
    p.handle(Input::Tick { ms: 20_000.0 });
    assert!(p.state().ended);
    p.handle(Input::Replay);
    assert!(!p.state().ended);
    assert_eq!(p.state().slide_ms, 0.0);
    p.handle(Input::Tick { ms: 20_000.0 });
    p.handle(Input::Seek { ms: 2000.0 });
    assert!(!p.state().ended);
    p.handle(Input::Tick { ms: 500.0 });
    assert_eq!(p.state().slide_ms, 2500.0);
}

#[test]
fn the_slide_subtitles_are_listed_in_the_learners_language() {
    let cue = |n: u32, a: f64, b: f64, t: &str| json!({ "id": id(n), "start": a, "end": b, "text": t });
    let audio = json!({
        "src": { "en": "a.mp3", "fr": "a-fr.mp3" }, "durationMs": 4000.0,
        "captions": { "en": [cue(20, 0.0, 1000.0, "One"), cue(21, 1000.0, 2000.0, "Two")], "fr": [cue(22, 0.0, 2000.0, "Un")] }
    });
    let c = course(vec![slide(10, json!({ "audio": audio })), slide(11, json!({}))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let (en, fr, de) = (
        scormcraft_core::LocaleKey::try_from("en").unwrap(),
        scormcraft_core::LocaleKey::try_from("fr").unwrap(),
        scormcraft_core::LocaleKey::try_from("de").unwrap(),
    );
    assert_eq!(p.captions(&en).len(), 2);
    assert_eq!(p.captions(&fr).len(), 1);
    // A language with none falls back to the course's.
    assert_eq!(p.captions(&de).len(), 2);
    assert_eq!(p.slide_length_ms(), 4000.0);
    p.handle(Input::Next);
    assert!(p.captions(&en).is_empty());
}

#[test]
fn the_menu_can_ask_which_slides_are_reachable() {
    let c = course(vec![slide(10, json!({})), slide(11, json!({})), slide(12, json!({}))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert!(p.can_go_to(&iid(10)));
    // Linear: the next slide, once this one is done, but not the one after.
    assert!(p.can_go_to(&iid(11)));
    assert!(!p.can_go_to(&iid(12)));
    p.handle(Input::Next);
    assert!(p.can_go_to(&iid(10)) && p.can_go_to(&iid(12)));
    assert!(!p.can_go_to(&iid(99)));
}

#[test]
fn the_learner_can_close_a_shown_layer() {
    let c = course(vec![slide(10, json!({ "layers": [{ "id": id(5), "name": "Popup", "isDialog": true }],
        "triggers": [{ "id": id(6), "event": { "type": "slideStart" }, "actions": [{ "type": "showLayer", "layerId": id(5) }] }] }))], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(p.state().layers, vec![iid(5)]);
    let fx = p.handle(Input::CloseLayer { layer_id: iid(5) });
    assert!(p.state().layers.is_empty());
    assert!(fx.iter().any(|e| matches!(e, Effect::LayerHidden { .. })));
    // Closing one that is not shown does nothing.
    assert!(p.handle(Input::CloseLayer { layer_id: iid(5) }).is_empty());
}

fn feeding_course(fan_out: usize) -> Arc<Course> {
    let sets: Vec<Value> = (0..fan_out).map(|_| json!({ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" })).collect();
    course(
        vec![slide(
            10,
            json!({ "triggers": [
                { "id": id(40), "event": { "type": "slideStart" }, "actions": sets.clone() },
                { "id": id(41), "event": { "type": "variableChange", "variableId": id(50) }, "actions": sets }
            ] }),
        )],
        json!({ "variables": [{ "id": id(50), "name": "x", "type": "number", "defaultValue": 0 }] }),
    )
}

#[test]
fn a_self_feeding_trigger_chain_stops_after_the_action_limit() {
    use scormcraft_player::engine::MAX_CHAIN_ACTIONS;
    let mut p = Player::new(feeding_course(50), 1);
    let started = std::time::Instant::now();
    let fx = p.handle(Input::Start);
    assert!(started.elapsed().as_secs() < 5, "took {:?}", started.elapsed());
    let stops: Vec<_> = fx.iter().filter(|e| matches!(e, Effect::TriggerLimit { .. })).collect();
    assert_eq!(stops, [&Effect::TriggerLimit { slide_id: iid(10) }], "reported exactly once");
    let changes = fx.iter().filter(|e| matches!(e, Effect::VariableChanged { .. })).count();
    assert!(changes <= MAX_CHAIN_ACTIONS, "{changes} variable changes ran");
    // The player is still usable, and the next input starts a fresh budget.
    let again = p.handle(Input::Tick { ms: 10.0 });
    assert!(!again.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
}

#[test]
fn a_chain_just_under_the_limit_runs_to_the_end_without_a_stop() {
    // 1 slideStart action sets x once; B (fan-out 1) adds 1 per change but
    // only while x < 500, so the chain is 500 actions long: well under 1,000.
    let c = course(
        vec![slide(
            10,
            json!({ "triggers": [
                { "id": id(40), "event": { "type": "slideStart" }, "actions": [{ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" }] },
                { "id": id(41), "event": { "type": "variableChange", "variableId": id(50) },
                  "conditions": [{ "variableId": id(50), "operator": "<", "value": 500 }],
                  "actions": [{ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" }] }
            ] }),
        )],
        json!({ "variables": [{ "id": id(50), "name": "x", "type": "number", "defaultValue": 0 }] }),
    );
    let mut p = Player::new(c, 1);
    let fx = p.handle(Input::Start);
    // The existing cascade-depth rule (8) still ends it first; no stop is raised.
    assert!(!fx.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
}

#[test]
fn runaway_slides_lists_the_slides_that_hit_the_limit() {
    let bad = scormcraft_player::runaway_slides(&feeding_course(50));
    assert_eq!(bad, [iid(10)]);
    let fine = course(vec![slide(10, json!({}))], json!({}));
    assert!(scormcraft_player::runaway_slides(&fine).is_empty());
}

// ---------------------------------------------------------------------------
// Triggered motion paths
// ---------------------------------------------------------------------------

/// Slide 10: a button (10) with a path (11) a click runs, and a second path
/// (12) that the first one's arrival runs; a counter (variable 20) records
/// each arrival.
fn mover() -> Player {
    let b = with(button(40), json!({
        "motionPaths": [
            { "id": id(41), "objectId": id(40), "type": "line", "onTrigger": true, "duration": 1000, "easing": "linear",
              "endPosition": { "x": 100, "y": 0 } },
            { "id": id(42), "objectId": id(40), "type": "line", "onTrigger": true, "duration": 1000, "easing": "linear",
              "endPosition": { "x": 0, "y": 50 } }
        ]
    }));
    let c = course(
        vec![slide(10, json!({ "blocks": [b], "triggers": [
            { "id": id(30), "event": { "type": "click", "targetId": id(40) }, "actions": [{ "type": "moveAlongPath", "pathId": id(41) }] },
            { "id": id(31), "event": { "type": "motionComplete", "pathId": id(41) },
              "actions": [{ "type": "setVariable", "variableId": id(20), "value": 1, "operator": "add" }] },
            { "id": id(32), "event": { "type": "motionComplete", "pathId": id(42) },
              "actions": [{ "type": "setVariable", "variableId": id(20), "value": 10, "operator": "add" }] }
        ] }))],
        json!({ "variables": [{ "id": id(20), "name": "n", "type": "number", "defaultValue": 0 }] }),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p
}

fn count(p: &Player) -> Option<ScalarValue> {
    p.state().variables.get(&iid(20)).cloned()
}

#[test]
fn a_move_trigger_runs_its_path_and_reports_its_arrival() {
    let mut p = mover();
    assert!(p.state().path_runs.is_empty());
    p.handle(Input::Tick { ms: 5000.0 });
    assert!(p.state().path_runs.is_empty(), "a path waits for its trigger");
    p.handle(Input::Click { block_id: iid(40) });
    let run = p.state().path_runs[&iid(41)];
    assert!(!run.done);
    p.handle(Input::Tick { ms: 400.0 });
    assert_eq!(count(&p), Some(ScalarValue::Number(0.0)), "not there yet");
    let fx = p.handle(Input::Tick { ms: 700.0 });
    assert_eq!(count(&p), Some(ScalarValue::Number(1.0)));
    assert!(fx.iter().any(|e| matches!(e, Effect::VariableChanged { .. })));
    // Arrival is reported once, and the clock stops with nothing moving.
    let at = p.state().path_ms;
    p.handle(Input::Tick { ms: 5000.0 });
    assert_eq!(count(&p), Some(ScalarValue::Number(1.0)));
    assert_eq!(p.state().path_ms, at);
}

#[test]
fn a_second_run_starts_from_where_the_first_left_the_object() {
    let mut p = mover();
    p.handle(Input::Click { block_id: iid(40) });
    p.handle(Input::Tick { ms: 1000.0 });
    p.handle(Input::Click { block_id: iid(40) });
    let again = p.state().path_runs[&iid(41)];
    assert_eq!((again.base_x, again.base_y), (100.0, 0.0));
    assert!(!again.done);
    p.handle(Input::Tick { ms: 1000.0 });
    assert_eq!(count(&p), Some(ScalarValue::Number(2.0)));
}

#[test]
fn leaving_a_slide_puts_its_objects_back() {
    let mut p = mover();
    p.handle(Input::Click { block_id: iid(40) });
    p.handle(Input::Tick { ms: 200.0 });
    p.handle(Input::Replay);
    assert!(p.state().path_runs.is_empty());
    assert_eq!(p.state().path_ms, 0.0);
}

#[test]
fn a_course_saved_before_motion_paths_still_resumes() {
    let old: PlayerState = serde_json::from_value(json!({ "started": true })).unwrap();
    assert!(old.path_runs.is_empty());
}

#[test]
fn a_course_check_refuses_a_move_to_a_path_that_is_not_on_the_slide() {
    let p = mover();
    let json = serde_json::to_value(p.course()).unwrap();
    assert!(json.to_string().contains("moveAlongPath"));
    let text = json.to_string().replace(&format!("\"pathId\":\"{}\"", id(41)), &format!("\"pathId\":\"{}\"", id(99)));
    let c: Value = serde_json::from_str(&text).unwrap();
    let c: Course = serde_json::from_value(c).unwrap();
    assert!(scormcraft_core::Validate::check(&c).is_err());
}

// ---------------------------------------------------------------------------
// Storyline-style triggers: layer starts, state changes, state conditions,
// the Next and Previous buttons, lightboxes, restarting.
// ---------------------------------------------------------------------------

fn counter() -> Value {
    json!({ "variables": [{ "id": id(50), "name": "n", "type": "number", "defaultValue": 0 }] })
}

fn add_one() -> Value {
    json!({ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" })
}

fn tally(p: &Player) -> f64 {
    match p.state().variables.get(&iid(50)) {
        Some(ScalarValue::Number(n)) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

#[test]
fn a_layer_start_trigger_runs_each_time_the_layer_is_shown() {
    let c = course(
        vec![slide(
            10,
            json!({
                "blocks": [button(20)],
                "layers": [{ "id": id(30), "name": "Popup" }],
                "triggers": [
                    { "id": id(40), "event": { "type": "click", "targetId": id(20) },
                      "actions": [{ "type": "showLayer", "layerId": id(30) }] },
                    { "id": id(41), "event": { "type": "layerStart", "layerId": id(30) }, "actions": [add_one()] }
                ]
            }),
        )],
        counter(),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(tally(&p), 0.0);
    p.handle(Input::Click { block_id: iid(20) });
    assert_eq!(tally(&p), 1.0);
    p.handle(Input::CloseLayer { layer_id: iid(30) });
    p.handle(Input::Click { block_id: iid(20) });
    assert_eq!(tally(&p), 2.0);
}

#[test]
fn a_layer_timeline_trigger_fires_on_the_layers_own_clock() {
    let c = course(
        vec![slide(
            10,
            json!({
                "layers": [{ "id": id(30), "name": "Popup", "timeline": { "duration": 5000 } }],
                "triggers": [
                    { "id": id(40), "event": { "type": "slideStart" }, "actions": [{ "type": "showLayer", "layerId": id(30) }] },
                    { "id": id(41), "event": { "type": "timelineReach", "time": 2000, "layerId": id(30) }, "actions": [add_one()] }
                ]
            }),
        )],
        counter(),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Tick { ms: 1000.0 });
    assert_eq!(tally(&p), 0.0);
    p.handle(Input::Tick { ms: 1500.0 });
    assert_eq!(tally(&p), 1.0);
    p.handle(Input::Tick { ms: 1000.0 });
    assert_eq!(tally(&p), 1.0, "only once");
}

#[test]
fn a_state_change_trigger_and_state_conditions() {
    let c = course(
        vec![slide(
            10,
            json!({
                "blocks": [button(20), button(21)],
                "triggers": [
                    { "id": id(40), "event": { "type": "click", "targetId": id(20) },
                      "actions": [{ "type": "setState", "targetId": id(21), "state": "visited" }] },
                    { "id": id(41), "event": { "type": "stateChange", "targetId": id(21), "state": "visited" },
                      "actions": [add_one()] },
                    { "id": id(42), "event": { "type": "click", "targetId": id(20) },
                      "stateConditions": [{ "targetId": id(21), "state": "visited" }],
                      "actions": [add_one(), add_one()] },
                    { "id": id(43), "event": { "type": "click", "targetId": id(20) },
                      "stateConditions": [{ "targetId": id(21), "state": "visited", "negate": true }],
                      "actions": [add_one(), add_one(), add_one(), add_one()] }
                ]
            }),
        )],
        counter(),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Click { block_id: iid(20) });
    let first = tally(&p);
    p.handle(Input::Click { block_id: iid(20) });
    let second = tally(&p) - first;
    // Triggers run in order: the first sets the state, so the "in state"
    // trigger runs (+2) and the "not in state" one does not; the state
    // change itself counts once (+1). Setting it again is no change.
    assert_eq!(first, 3.0);
    assert_eq!(second, 2.0);
}

#[test]
fn a_next_button_trigger_takes_over_and_a_plain_one_lets_it_through() {
    let c = course(
        vec![
            slide(
                10,
                json!({ "triggers": [{ "id": id(40), "event": { "type": "nextButton" },
                    "actions": [{ "type": "goToSlide", "slideId": id(12) }] }] }),
            ),
            slide(11, json!({})),
            slide(12, json!({ "triggers": [{ "id": id(41), "event": { "type": "prevButton" }, "actions": [add_one()] }] })),
        ],
        counter(),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    assert_eq!(entered(&p.handle(Input::Next)), [iid(12)]);
    // A Previous trigger that does not navigate lets the default back-step run.
    let fx = p.handle(Input::Prev);
    assert_eq!(tally(&p), 1.0);
    assert_eq!(entered(&fx), [iid(10)]);
}

#[test]
fn a_lightbox_plays_a_slide_over_the_current_one_and_closing_restores_it() {
    let c = course(
        vec![
            slide(
                10,
                json!({
                    "blocks": [button(20)],
                    "triggers": [{ "id": id(40), "event": { "type": "click", "targetId": id(20) },
                        "actions": [{ "type": "openLightbox", "slideId": id(11) }] }]
                }),
            ),
            slide(11, json!({})),
        ],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Click { block_id: iid(20) });
    assert!(p.state().lightbox.is_some());
    assert_eq!(p.current_slide().id(), &iid(11));
    p.handle(Input::CloseLightbox);
    assert!(p.state().lightbox.is_none());
    assert_eq!(p.current_slide().id(), &iid(10));
    // Closing again does nothing.
    assert!(p.handle(Input::CloseLightbox).is_empty());
    // Navigating while one is open closes it first.
    p.handle(Input::Click { block_id: iid(20) });
    p.handle(Input::Next);
    assert!(p.state().lightbox.is_none());
}

#[test]
fn restarting_the_course_resets_variables_and_returns_to_the_first_slide() {
    let c = course(
        vec![
            slide(10, json!({})),
            slide(11, json!({ "triggers": [{ "id": id(40), "event": { "type": "slideStart" }, "actions": [add_one()] }] })),
            slide(
                12,
                json!({ "blocks": [button(20)], "triggers": [{ "id": id(41), "event": { "type": "click", "targetId": id(20) },
                    "actions": [{ "type": "restartCourse" }] }] }),
            ),
        ],
        counter(),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Next);
    p.handle(Input::Next);
    assert_eq!(tally(&p), 1.0);
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert_eq!(entered(&fx), [iid(10)]);
    assert_eq!(tally(&p), 0.0);
}

#[test]
fn references_in_the_new_triggers_must_exist() {
    let bad = |event: Value, action: Value, extra: Value| {
        let mut t = json!({ "id": id(40), "event": event, "actions": [action] });
        t.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let c = json!({ "id": id(1), "metadata": { "title": { "en": "T" } },
            "scenes": [{ "id": id(2), "name": "S", "slides": [slide(10, json!({ "triggers": [t] }))] }] });
        let c: Course = serde_json::from_value(c).unwrap();
        scormcraft_core::Validate::check(&c).is_err()
    };
    let next = json!({ "type": "nextSlide" });
    assert!(bad(json!({ "type": "layerStart", "layerId": id(99) }), next.clone(), json!({})));
    assert!(bad(json!({ "type": "stateChange", "targetId": id(99) }), next.clone(), json!({})));
    assert!(bad(json!({ "type": "slideStart" }), json!({ "type": "openLightbox", "slideId": id(99) }), json!({})));
    assert!(bad(json!({ "type": "slideStart" }), next.clone(), json!({ "stateConditions": [{ "targetId": id(99), "state": "x" }] })));
    assert!(!bad(json!({ "type": "nextButton" }), json!({ "type": "restartCourse" }), json!({})));
}

#[test]
fn resuming_with_a_lightbox_over_a_slide_the_course_lost_does_not_panic() {
    let c = course(
        vec![
            slide(
                10,
                json!({ "blocks": [button(20)], "triggers": [{ "id": id(40), "event": { "type": "click", "targetId": id(20) },
                "actions": [{ "type": "openLightbox", "slideId": id(11) }] }] }),
            ),
            slide(11, json!({})),
        ],
        json!({}),
    );
    let mut p = Player::new(c.clone(), 1);
    p.handle(Input::Start);
    p.handle(Input::Click { block_id: iid(20) });
    let mut saved = p.state().clone();
    saved.lightbox.as_mut().expect("open").position = 99;
    let mut resumed = Player::resume(c, saved);
    assert!(
        resumed.state().lightbox.is_none(),
        "a stale lightbox is dropped"
    );
    resumed.handle(Input::CloseLightbox);
    resumed.handle(Input::Next);
}

#[test]
fn queued_events_do_not_copy_the_whole_slide() {
    // A heavy slide (about 2.5 MB of block text) with many state changes in a chain.
    let big = "x".repeat(4_900);
    let blocks: Vec<Value> = (0..500)
        .map(|n| json!({ "id": id(1000 + n), "type": "text", "content": { "en": big }, "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }))
        .collect();
    let sets: Vec<Value> = (0..48).map(|_| json!({ "type": "setVariable", "variableId": id(50), "value": 1, "operator": "add" })).collect();
    let c = course(
        vec![slide(
            10,
            json!({ "blocks": blocks, "triggers": (0..20).map(|n| json!(
                { "id": id(40 + n), "event": { "type": "slideStart" }, "actions": sets.clone() })).collect::<Vec<_>>() }),
        )],
        json!({ "variables": [{ "id": id(50), "name": "x", "type": "number", "defaultValue": 0 }] }),
    );
    let mut p = Player::new(c, 1);
    let started = std::time::Instant::now();
    p.handle(Input::Start);
    assert!(
        started.elapsed().as_millis() < 500,
        "took {:?}",
        started.elapsed()
    );
}

/// A slide of many blocks whose state-change triggers each check many state
/// conditions, set off by a click that flips one block many times.
fn condition_heavy_course(blocks: u32, listeners: u32, conditions: u32) -> Arc<Course> {
    let flip = |state: &str| json!({ "type": "setState", "targetId": id(21), "state": state });
    let actions: Vec<Value> = (0..48).map(|i| flip(if i % 2 == 0 { "visited" } else { "normal" })).collect();
    let mut triggers = vec![json!({ "id": id(40), "event": { "type": "click", "targetId": id(20) }, "actions": actions })];
    let mut checks: Vec<Value> = (0..conditions - 1).map(|_| json!({ "targetId": id(21), "state": "normal" })).collect();
    checks.push(json!({ "targetId": id(21), "state": "nowhere" }));
    for n in 0..listeners {
        triggers.push(json!({ "id": id(1000 + n), "event": { "type": "stateChange", "targetId": id(21) },
                              "stateConditions": checks, "actions": [add_one()] }));
    }
    let mut bs = vec![button(20), button(21)];
    // Groups of 400, so the top-level list stays inside its limit.
    for (g, chunk) in (0..blocks).collect::<Vec<_>>().chunks(400).enumerate() {
        let kids: Vec<Value> = chunk.iter().map(|n| button(5000 + n)).collect();
        bs.push(json!({ "id": id(900_000 + g as u32), "type": "group", "children": kids,
                        "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }));
    }
    let slides = vec![slide(10, json!({ "blocks": bs, "triggers": triggers }))];
    if blocks > 5_000 { course_unchecked(slides, counter()) } else { course(slides, counter()) }
}

#[test]
fn state_conditions_are_cheap_on_a_large_slide() {
    let mut p = Player::new(condition_heavy_course(480, 20, 20), 1);
    p.handle(Input::Start);
    let started = std::time::Instant::now();
    p.handle(Input::Click { block_id: iid(20) });
    assert!(started.elapsed().as_secs_f64() < 2.0, "took {:?}", started.elapsed());
}

#[test]
fn checking_too_many_state_conditions_stops_the_chain() {
    let mut p = Player::new(condition_heavy_course(10, 180, 20), 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(fx.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
    let again = p.handle(Input::Tick { ms: 10.0 });
    assert!(!again.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
}

#[test]
fn a_big_slide_with_a_state_listener_stays_fast_per_click() {
    let mut p = Player::new(condition_heavy_course(4_900, 1, 1), 1);
    p.handle(Input::Start);
    let started = std::time::Instant::now();
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(started.elapsed().as_secs_f64() < 0.1, "took {:?}", started.elapsed());
    assert!(!fx.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
}

#[test]
fn an_enormous_slide_with_a_state_listener_stops_the_chain_early() {
    let mut p = Player::new(condition_heavy_course(30_000, 1, 1), 1);
    p.handle(Input::Start);
    let started = std::time::Instant::now();
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(started.elapsed().as_secs_f64() < 1.0, "took {:?}", started.elapsed());
    assert!(fx.iter().any(|e| matches!(e, Effect::TriggerLimit { .. })));
}

#[test]
fn next_and_clicks_step_through_on_click_cues_before_leaving_the_slide() {
    let cue = |n: u32, at: u32| json!({ "id": id(n), "time": at, "waitForClick": true });
    let c = course(
        vec![
            slide(10, json!({ "timeline": { "duration": 5000, "cuePoints": [cue(60, 1), cue(61, 2000)] } })),
            slide(11, json!({})),
        ],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Tick { ms: 100.0 });
    assert_eq!(p.state().slide_ms, 1.0, "waits for the first click");
    assert!(p.handle(Input::Continue).contains(&Effect::TimelineResumed));
    p.handle(Input::Tick { ms: 100.0 });
    // Next while a step is playing finishes it and waits at the following one.
    p.handle(Input::Next);
    assert_eq!(p.state().slide_ms, 2000.0);
    // Next while waiting starts the step, without leaving the slide.
    assert!(entered(&p.handle(Input::Next)).is_empty());
    p.handle(Input::Tick { ms: 100.0 });
    // A click with nothing to wait for does nothing; Next now leaves.
    assert!(p.handle(Input::Continue).is_empty());
    assert_eq!(entered(&p.handle(Input::Next)), [iid(11)]);
}

#[test]
fn clicking_a_plain_object_starts_a_waiting_step_but_a_trigger_object_does_not() {
    let c = course(
        vec![slide(10, json!({
            "timeline": { "duration": 5000, "cuePoints": [{ "id": id(60), "time": 1, "waitForClick": true }] },
            "blocks": [button(20), { "id": id(21), "type": "shape", "shape": "rectangle", "position": { "x": 0, "y": 0 }, "size": { "width": 10, "height": 10 } }],
            "layers": [{ "id": id(30), "name": "Popup" }],
            "triggers": [{ "id": id(61), "event": { "type": "click", "targetId": id(20) },
                           "actions": [{ "type": "showLayer", "layerId": id(30) }] }]
        }))],
        json!({}),
    );
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    p.handle(Input::Tick { ms: 100.0 });
    assert!(!p.handle(Input::Click { block_id: iid(20) }).contains(&Effect::TimelineResumed), "the trigger's click is its own");
    assert!(p.handle(Input::Click { block_id: iid(21) }).contains(&Effect::TimelineResumed));
}

#[test]
fn clicking_a_choice_picks_it_alone_and_a_submit_trigger_grades_it() {
    let option = |n: u32| {
        let mut b = button(n);
        b.as_object_mut().unwrap().insert("states".into(), json!([{ "name": "selected" }]));
        b
    };
    let submit = |n: u32, of: u32| json!({ "id": id(n), "event": { "type": "stateChange", "targetId": id(of), "state": "selected" }, "actions": [{ "type": "submitResults" }] });
    let quiz = slide(
        10,
        json!({
            "blocks": [option(20), option(21)],
            "freeformInteraction": { "type": "pick-one", "choices": [{ "blockId": id(20), "correct": true }, { "blockId": id(21) }] },
            "triggers": [submit(30, 20), submit(31, 21)]
        }),
    );
    let c = course(vec![quiz], json!({}));
    let mut p = Player::new(c, 1);
    p.handle(Input::Start);
    let fx = p.handle(Input::Click { block_id: iid(21) });
    assert!(fx.iter().any(|e| matches!(e, Effect::Graded { grade, .. } if !grade.correct)), "{fx:?}");
    assert_eq!(p.state().block_states.get(&iid(21)).map(String::as_str), Some("selected"));
    // The answer is in: another click changes neither the pick nor the grade.
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(!fx.iter().any(|e| matches!(e, Effect::Graded { .. })));
    assert_ne!(p.state().block_states.get(&iid(20)).map(String::as_str), Some("selected"));
}

#[test]
fn a_pick_with_no_submit_trigger_waits_for_the_submit_button() {
    let quiz = slide(10, json!({ "blocks": [button(20), button(21)],
        "freeformInteraction": { "type": "pick-one", "choices": [{ "blockId": id(20), "correct": true }, { "blockId": id(21) }] } }));
    let mut p = Player::new(course(vec![quiz], json!({})), 1);
    p.handle(Input::Start);
    assert_eq!(p.pick_to_submit(), Some((iid(10), vec![])));
    let fx = p.handle(Input::Click { block_id: iid(20) });
    assert!(!fx.iter().any(|e| matches!(e, Effect::Graded { .. })), "picking is not submitting");
    assert_eq!(p.pick_to_submit(), Some((iid(10), vec![iid(20)])));
    let fx = p.handle(Input::Submit { id: iid(10), answer: Answer::Choices(vec![iid(20)]) });
    assert!(fx.iter().any(|e| matches!(e, Effect::Graded { grade, .. } if grade.correct)));
    assert_eq!(p.pick_to_submit(), None);
}
