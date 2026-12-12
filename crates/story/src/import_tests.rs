//! The importer on a small synthetic Storyline file (see `testing`).

use std::collections::BTreeMap;

use scormcraft_core::schema::{
    AnimationType, BlockKind, ComparisonOperator, Course, Easing, LinkTarget, QuestionKind, ScalarValue, Slide, SlideKind, SlideRevisit, TimelineMode,
    TriggerAction, TriggerEvent, VariableType,
};
use scormcraft_core::{Id, Validate};

use crate::archive::testing::zip_of;
use crate::testing::{self, AUDIO, PIC, VTT};
use crate::{import, ImportError, Imported};

fn imported() -> Imported {
    import(&testing::story_zip()).expect("the synthetic story imports")
}

fn with_files(edit: impl FnOnce(&mut Vec<(String, Vec<u8>)>)) -> Result<Imported, ImportError> {
    let mut files = testing::files();
    edit(&mut files);
    import(&testing::zip_of_owned(&files))
}

fn replace(files: &mut [(String, Vec<u8>)], path: &str, from: &str, to: &str) {
    let f = files.iter_mut().find(|(p, _)| p == path).expect("file");
    let before = String::from_utf8(f.1.clone()).unwrap();
    assert!(before.contains(from), "{path} has no {from:?}");
    let text = before.replace(from, to);
    f.1 = text.into_bytes();
}

fn slide<'a>(c: &'a Course, name: &str) -> &'a Slide {
    c.slides().find(|s| s.base.name == name).unwrap_or_else(|| panic!("no slide {name}"))
}

fn welcome(c: &Course) -> &Slide {
    slide(c, "Welcome")
}

fn block<'a>(s: &'a Slide, name: &str) -> &'a scormcraft_core::schema::Block {
    s.all_blocks().into_iter().find(|b| b.base.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no block {name}"))
}

fn has_note(i: &Imported, part: &str) -> bool {
    i.notes.iter().any(|n| n.contains(part))
}

#[test]
fn scenes_slides_and_course_details() {
    let got = imported();
    let c = &got.course;
    assert!(c.check().is_ok());
    let scenes: Vec<_> = c.scenes.iter().map(|s| (s.name.as_str(), s.slides.iter().map(|s| s.base.name.as_str()).collect::<Vec<_>>())).collect();
    assert_eq!(scenes, [("Introduction", vec!["Welcome", "Second"]), ("Check", vec!["Question 1", "Results"])]);
    let kinds: Vec<_> = c.slides().map(|s| std::mem::discriminant(&s.kind)).collect();
    assert_eq!(kinds[0], std::mem::discriminant(&SlideKind::Content));
    assert!(matches!(slide(c, "Question 1").kind, SlideKind::Quiz { .. }));
    assert!(matches!(slide(c, "Results").kind, SlideKind::Results { .. }));
    assert_eq!((c.stage_size.width, c.stage_size.height), (960, 540));
    assert_eq!(c.metadata.title.get("en-US"), Some("Safety Basics"));
    assert_eq!(c.metadata.author.as_deref(), Some("Pat Author"));
    assert_eq!(c.metadata.language.as_str(), "en-US");
    assert_eq!(c.metadata.created_at.to_rfc3339(), "2021-09-08T16:43:00.353348800+00:00");
    assert_eq!(c.scoring.passing_score, 70.0);
    let w = welcome(c);
    assert_eq!(w.base.notes.as_deref(), Some("Speaker notes here."));
    assert_eq!(w.base.duration, Some(5000.0));
    assert_eq!(w.base.revisit_behavior, SlideRevisit::Reset);
    assert!(has_note(&got, "Slide masters"), "{:?}", got.notes);
}

#[test]
fn a_text_box_keeps_its_words_look_position_and_timing() {
    let got = imported();
    let b = block(welcome(&got.course), "Text Box");
    let BlockKind::Text { content, style } = &b.kind else { panic!("not text") };
    assert_eq!(content.get("en-US"), Some("<p style=\"margin-top:0px;margin-bottom:0px\">Big bold</p>"));
    assert_eq!(style.font_family, "Montserrat");
    assert_eq!(style.font_size, 32.0);
    assert_eq!(style.color.as_str(), "#112233");
    assert_eq!(style.font_weight, scormcraft_core::schema::FontWeight::W700);
    assert_eq!(style.text_align, scormcraft_core::schema::TextAlign::Center);
    assert_eq!(style.vertical_align, scormcraft_core::schema::VerticalAlign::Center);
    assert_eq!((b.base.position.x, b.base.position.y, b.base.size.width, b.base.size.height), (100.0, 50.0, 400.0, 60.0));
    assert_eq!((b.base.timeline_mode, b.base.start_sec), (Some(TimelineMode::UntilEnd), Some(0.5)));
    let fade = welcome(&got.course).base.timeline.as_ref().unwrap().entries.iter().find(|e| e.object_id == b.base.id).unwrap();
    assert_eq!((fade.animation, fade.start_time, fade.duration, fade.easing), (AnimationType::FadeIn, 500.0, 750.0, Easing::Linear));
}

#[test]
fn pictures_become_images_with_placeholder_files() {
    let got = imported();
    let b = block(welcome(&got.course), "Logo");
    let BlockKind::Image { src, alt, .. } = &b.kind else { panic!("not an image") };
    assert_eq!(alt.get("en-US"), Some("The logo"));
    assert_eq!(b.base.rotation, 90.0);
    assert_eq!(b.base.timeline_mode, Some(TimelineMode::Always));
    let asset = got.assets.iter().find(|a| a.placeholder == src.as_str()).expect("the file is returned");
    assert_eq!((asset.mime_type.as_str(), asset.bytes.as_slice()), ("image/png", PIC));
    assert!(src.as_str().starts_with(crate::PLACEHOLDER_PREFIX));
}

#[test]
fn narration_becomes_slide_audio_with_captions_and_its_script() {
    let got = imported();
    let w = welcome(&got.course);
    let a = w.base.audio.as_ref().expect("slide audio");
    let en = scormcraft_core::LocaleKey::try_from("en-US").unwrap();
    assert_eq!(a.duration_ms, Some(3000.0));
    assert!(a.autoplay);
    let cues: Vec<_> = a.captions[&en].iter().map(|c| (c.start, c.end, c.text.as_str())).collect();
    assert_eq!(cues, [(0.0, 1500.0, "Hello there."), (1500.0, 3000.0, "Welcome aboard.")]);
    let g = &a.generated[&en];
    assert_eq!((g.engine.as_str(), g.voice.as_str(), g.text.as_str()), ("elevenlabs", "voice123", "Hello there.\nWelcome aboard."));
    let file = got.assets.iter().find(|x| x.placeholder == a.src[&en].as_str()).unwrap();
    assert_eq!((file.mime_type.as_str(), file.bytes.as_slice()), ("audio/mpeg", AUDIO));
    assert!(w.all_blocks().iter().all(|b| !matches!(b.kind, BlockKind::Audio { .. })), "the narration is not also a block");
    assert!(a.start_ms > 0.0, "it starts partway into the slide, as in the file");
    assert!(has_note(&got, "ElevenLabs"));
    assert!(VTT.contains("Hello there"));
}

#[test]
fn buttons_have_labels_fill_line_and_states() {
    let got = imported();
    let b = block(welcome(&got.course), "Button");
    let BlockKind::Button { label, .. } = &b.kind else { panic!("not a button") };
    assert_eq!(label.get("en-US"), Some("Start"));
    assert_eq!(b.base.fill.as_ref().map(|c| c.as_str()), Some("#29b494"));
    assert_eq!(b.base.border.as_ref().map(|x| (x.width, x.color.as_str().to_owned())), Some((2.0, "#000000".to_owned())));
    assert_eq!(b.base.initial_state, "normal");
    let names: Vec<_> = b.base.states.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["hover", "disabled"]);
    let hover = b.base.states[0].overrides.as_ref().unwrap();
    assert_eq!(hover["fill"], "#ff0000");
    assert_eq!(hover["label"], "Start now");
    assert!(b.base.states[1].overrides.is_none(), "disabled looks like normal");
    assert_eq!((b.base.timeline_mode, b.base.start_sec), (Some(TimelineMode::UntilEnd), Some(2.0)));
}

#[test]
fn a_button_that_says_no_fill_for_itself_takes_its_normal_states_colour() {
    // Storyline often writes `noFill` on the object around a button; its look is the Normal state's.
    let outer = r#"</stateLst>
  <bG><solidFill><clr><srgbClr val="29B494"/></clr></solidFill><solidLine><clr><srgbClr val="000000"/></clr></solidLine><lineStyle w="2"/></bG>"#;
    let got = with_files(|f| replace(f, "story/slides/slide.xml", outer, "</stateLst>\n  <bG><noFill/><noLine/></bG>")).unwrap();
    let b = block(welcome(&got.course), "Button");
    assert_eq!(b.base.fill.as_ref().map(|c| c.as_str()), Some("#29b494"));
}

#[test]
fn a_layout_marker_looks_like_its_normal_state_and_the_layouts_triggers_run() {
    // A results marker: drawn blue, its Normal state grey; its "correct"
    // state empties it and draws a tick, which comes across as the tick's colour.
    let state = |name: &str, fill: &str, extra: &str| {
        format!(r#"<state name="{name}"><shapeLst><oval name="Dot"><bG>{fill}<noLine/></bG><loc l="0" t="0" r="21" b="21"/></oval>{extra}</shapeLst></state>"#)
    };
    let solid = |c: &str| format!(r#"<solidFill><clr><srgbClr val="{c}"/></clr></solidFill>"#);
    let tick = format!(r#"<importedVector name="Tick"><bG>{}<noLine/></bG><loc l="0" t="0" r="21" b="21"/></importedVector>"#, solid("1A1AFF"));
    let layout = format!(
        r#"<layout g="lay-g" internalG="lay1"><shapeLst>
  <oval g="lay-dot" name="Dot" initState="Normal"><trigLst/><stateLst>{}{}</stateLst><bG>{}<solidLine><clr><srgbClr val="385D8A"/></clr></solidLine></bG><loc l="425" t="420" r="446" b="441"/></oval>
</shapeLst><trigLst><trig g="lay-t"><data enabled="true" event="OnStart" action="changeShapeState" actSubType="next"><shape setStateG="lay-dot" setStateName="correct" setstateop="ass"><stateLst/></shape></data><condLst/></trig></trigLst></layout>"#,
        state("Normal", &solid("D9D9D9"), ""),
        state("correct", "<noFill/>", &tick),
        solid("4F81BD")
    );
    let got = with_files(|f| {
        let l = f.iter_mut().find(|(p, _)| p == "story/slideLayouts/slideLayout.xml").unwrap();
        l.1 = layout.as_bytes().to_vec();
    })
    .unwrap();
    let w = welcome(&got.course);
    let dot = block(w, "Dot");
    assert_eq!(dot.base.fill.as_ref().map(|c| c.as_str()), Some("#d9d9d9"), "grey like its Normal state, not the blue it was drawn with");
    let correct = dot.base.states.iter().find(|s| s.name == "correct").expect("the correct state");
    assert_eq!(correct.overrides.as_ref().and_then(|o| o.get("fill")).and_then(|v| v.as_str()), Some("#1a1aff"));
    let sets = w.base.triggers.iter().any(|t| t.actions.iter().any(|a| serde_json::to_value(a).unwrap()["targetId"] == serde_json::json!(dot.base.id.as_str())));
    assert!(sets, "the layout's trigger sets the marker's state on the slide");
    assert!(got.course.check().is_ok());
}

#[test]
fn a_tile_says_what_its_normal_state_says_centred_when_unset() {
    // A tile copied from another keeps the other's words for itself; its
    // Normal state, which is what Storyline draws, has its own.
    let layout = r#"<layout g="lay-g" internalG="lay1"><shapeLst>
  <rect g="lay-tile" name="Tile" vertAlign="not" initState="Normal"><trigLst/><stateLst><state name="Normal"><shapeLst><rect name="Tile" vertAlign="not"><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="0" t="0" r="256" b="720"/><plain>Second tile</plain></rect></shapeLst></state></stateLst><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="256" t="0" r="512" b="720"/><plain>First tile</plain></rect>
  <rect g="lay-panel" name="Panel" initState="Normal"><trigLst/><stateLst><state name="Normal"><shapeLst><rect name="Panel"><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="0" t="0" r="376" b="720"/></rect></shapeLst></state></stateLst><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="0" t="0" r="376" b="720"/><plain>First tile</plain></rect>
  <textBox g="lay-note" name="Note" vertAlign="not"><trigLst/><stateLst/><bG><noFill/></bG><loc l="600" t="0" r="900" b="100"/><plain>A note</plain></textBox>
</shapeLst></layout>"#;
    let got = with_files(|f| {
        let l = f.iter_mut().find(|(p, _)| p == "story/slideLayouts/slideLayout.xml").unwrap();
        l.1 = layout.as_bytes().to_vec();
    })
    .unwrap();
    let w = welcome(&got.course);
    let tile = block(w, "Tile");
    let BlockKind::Text { content, style, .. } = &tile.kind else { panic!("{:?}", tile.kind) };
    let words = content.get("en-US").unwrap();
    assert!(words.contains("Second tile") && !words.contains("First tile"), "{words}");
    assert_eq!(style.vertical_align, scormcraft_core::schema::VerticalAlign::Center, "a shape centres its words unless it says otherwise");
    assert!(matches!(block(w, "Panel").kind, BlockKind::Shape { .. }), "a Normal state with no words draws none");
    let note = got.course.slide_masters.iter().flat_map(|m| &m.blocks).find(|b| b.base.name.as_deref() == Some("Note")).expect("plain words go in the master");
    let BlockKind::Text { style, .. } = &note.kind else { panic!() };
    assert_eq!(style.vertical_align, scormcraft_core::schema::VerticalAlign::Top, "a text box starts at the top");
}

#[test]
fn a_slides_layout_objects_show_behind_it_locked_and_placeholders_do_not() {
    let layout = r#"<layout g="lay-g" internalG="lay1"><bg><solidFill><clr><srgbClr val="000132"/></clr></solidFill></bg><shapeLst>
  <rect g="lay-panel" name="Side panel"><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="44546A"/></clr></solidFill><noLine/></bG><loc l="0" t="0" r="420" b="540"/></rect>
  <ph g="lay-ph" name="Title placeholder"><trigLst/><stateLst/><loc l="20" t="20" r="400" b="80"/></ph>
  <rightTriangle g="lay-tri" name="Right Triangle" rot="90"><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="000033"/></clr></solidFill></bG><loc l="283.75" t="135.25" r="823.75" b="404.75"/></rightTriangle>
</shapeLst></layout>"#;
    let got = with_files(|f| {
        let l = f.iter_mut().find(|(p, _)| p == "story/slideLayouts/slideLayout.xml").unwrap();
        l.1 = layout.as_bytes().to_vec();
    })
    .unwrap();
    let w = welcome(&got.course);
    // Objects that are only looked at go into a slide master the slide uses.
    let master = got.course.slide_masters.iter().find(|m| Some(&m.id) == w.base.slide_master_id.as_ref()).expect("a slide master");
    let drawn = |name: &str| master.blocks.iter().find(|b| b.base.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no master block {name}"));
    let panel = drawn("Side panel");
    assert_eq!(panel.base.fill.as_ref().map(|c| c.as_str()), Some("#44546a"));
    assert!(w.base.blocks.iter().chain(&master.blocks).all(|b| b.base.name.as_deref() != Some("Title placeholder")));
    let tri = drawn("Right Triangle");
    assert!(matches!(tri.kind, BlockKind::Shape { shape: scormcraft_core::schema::ShapeKind::RightTriangle, .. }));
    assert_eq!(tri.base.rotation, 90.0);
    assert!(got.course.check().is_ok());
}

#[test]
fn shapes_keep_fill_transparency_radius_and_effects() {
    let got = imported();
    let w = welcome(&got.course);
    let b = block(w, "Panel");
    assert!(matches!(b.kind, BlockKind::Shape { shape: scormcraft_core::schema::ShapeKind::Rectangle, .. }));
    assert_eq!(b.base.fill.as_ref().map(|c| c.as_str()), Some("rgba(68,114,196,0.5)"));
    assert!(b.base.border.as_ref().is_some_and(|x| (x.radius - 8.33).abs() < 0.01));
    assert_eq!((b.base.timeline_mode, b.base.duration_sec), (Some(TimelineMode::Windowed), Some(2.5)));
    let effects: Vec<_> = w.base.timeline.as_ref().unwrap().entries.iter().filter(|e| e.object_id == b.base.id).map(|e| (e.animation, e.start_time, e.duration)).collect();
    assert_eq!(effects, [(AnimationType::SlideUp, 0.0, 1000.0), (AnimationType::FadeOut, 2000.0, 500.0)]);
}

#[test]
fn groups_hold_children_relative_to_their_origin() {
    let got = imported();
    let g = block(welcome(&got.course), "Group");
    let BlockKind::Group { children } = &g.kind else { panic!("not a group") };
    assert_eq!(children.len(), 1);
    let c = &children[0];
    assert_eq!((c.base.position.x, c.base.position.y), (10.0, 10.0));
    assert!(matches!(&c.kind, BlockKind::Text { content, .. } if content.get("en-US") == Some("<p>In a group</p>")));
}

#[test]
fn layers_keep_their_settings_and_a_close_button_hides_its_own_layer() {
    let got = imported();
    let w = welcome(&got.course);
    let l = &w.base.layers[0];
    assert_eq!(l.name, "Popup");
    assert!(l.is_dialog && l.prevent_base_interaction && l.pause_base_timeline && !l.visible);
    assert_eq!(l.revisit_behavior, scormcraft_core::schema::LayerRevisit::Resume);
    assert!(l.hide_other_layers, "Storyline's default: showing a layer hides the others");
    assert_eq!(l.blocks.len(), 2);
    let close = l.blocks.iter().find(|b| b.base.name.as_deref() == Some("Close group")).unwrap();
    let hide = w.base.triggers.iter().find(|t| matches!(&t.event, TriggerEvent::Click { target_id } if target_id == &close.base.id)).unwrap();
    assert_eq!(hide.actions, [TriggerAction::HideLayer { layer_id: l.id.clone() }]);
}

#[test]
fn triggers_become_scormcraft_triggers_and_the_rest_are_noted() {
    let got = imported();
    let w = welcome(&got.course);
    let button = block(w, "Button").base.id.clone();
    let layer = w.base.layers[0].id.clone();
    let of_button: Vec<_> = w.base.triggers.iter().filter(|t| matches!(&t.event, TriggerEvent::Click { target_id } if *target_id == button)).collect();
    assert_eq!(of_button.len(), 4);
    assert_eq!(of_button[0].actions, [TriggerAction::ShowLayer { layer_id: layer }]);
    let next = got.course.find_slide(match &of_button[1].actions[0] {
        TriggerAction::GoToSlide { slide_id } => slide_id,
        other => panic!("{other:?}"),
    });
    assert_eq!(next.map(|s| s.base.name.as_str()), Some("Second"));
    assert!(matches!(&of_button[2].actions[0], TriggerAction::SetVariable { value: ScalarValue::Number(n), .. } if *n == 1.0));
    assert_eq!(of_button[3].actions, [TriggerAction::OpenUrl { url: "https://example.com/more".into(), target: LinkTarget::Blank }]);
    let disabled = w.base.triggers.iter().find(|t| t.event == TriggerEvent::SlideStart && matches!(&t.actions[0], TriggerAction::SetState { .. })).unwrap();
    assert_eq!(disabled.actions, [TriggerAction::SetState { target_id: button, state: "disabled".into() }]);
    let set_name = w.base.triggers.iter().find(|t| matches!(&t.actions[0], TriggerAction::SetVariable { value: ScalarValue::String(_), .. })).unwrap();
    assert_eq!(set_name.event, TriggerEvent::SlideStart);
    // A Next button that only goes on to the next slide is the button itself; one that jumps ahead is kept.
    assert_eq!(w.base.triggers.len(), 8);
    let ahead = w.base.triggers.iter().find(|t| t.event == TriggerEvent::NextButton).unwrap();
    let TriggerAction::GoToSlide { slide_id } = &ahead.actions[0] else { panic!("{:?}", ahead.actions) };
    assert_eq!(got.course.find_slide(slide_id).map(|s| s.base.name.as_str()), Some("Question 1"));
}

#[test]
fn variables_skip_the_players_own() {
    let got = imported();
    let vars: Vec<_> = got.course.variables.iter().map(|v| (v.name.as_str(), v.kind, v.default_value.clone())).collect();
    assert_eq!(
        vars,
        [
            ("Score", VariableType::Number, ScalarValue::Number(2.0)),
            ("Learner", VariableType::String, ScalarValue::String("Ann".into())),
            ("Seen", VariableType::Boolean, ScalarValue::Bool(true)),
        ]
    );
}

#[test]
fn a_question_slide_becomes_a_quiz_placed_where_its_choices_were() {
    let got = imported();
    let s = slide(&got.course, "Question 1");
    let SlideKind::Quiz { question } = &s.kind else { panic!("not a quiz") };
    assert_eq!(question.base.prompt.get("en-US"), Some("Pick the right one"));
    let QuestionKind::MultipleChoice { choices, allow_multiple } = &question.kind else { panic!("not multiple choice") };
    let got_choices: Vec<_> = choices.iter().map(|c| (c.text.get("en-US").unwrap(), c.correct)).collect();
    assert_eq!(got_choices, [("Wrong", false), ("Right", true)]);
    assert!(!allow_multiple);
    assert_eq!(question.base.max_attempts, Some(1));
    assert_eq!(question.base.feedback.as_ref().unwrap().correct.as_ref().unwrap().get("en-US"), Some("Hello there.\nWelcome aboard."));
    let p = question.base.placement.as_ref().expect("placed");
    let boxes: Vec<_> = p.choices.iter().map(|b| (b.position.x, b.position.y, b.size.width, b.size.height)).collect();
    assert_eq!(boxes, [(20.0, 200.0, 880.0, 40.0), (20.0, 250.0, 880.0, 40.0)]);
    // The title and Submit stay, and Submit submits.
    assert_eq!(s.base.blocks.len(), 2);
    let submit = s.base.blocks.iter().find(|b| matches!(b.kind, BlockKind::Button { .. })).expect("Submit");
    assert!(s.base.triggers.iter().any(|t| matches!(&t.event, TriggerEvent::Click { target_id } if target_id == submit.id()) && t.actions == [TriggerAction::SubmitResults]));
    assert!(s.base.layers.is_empty(), "feedback layers became the question's feedback");
}

#[test]
fn a_results_slide_uses_the_pass_mark_and_submits_results() {
    let got = imported();
    let s = slide(&got.course, "Results");
    assert!(matches!(s.kind, SlideKind::Results { passing_score, .. } if passing_score == 70.0));
    assert_eq!(s.base.triggers.len(), 1);
    assert_eq!(s.base.triggers[0].event, TriggerEvent::SlideStart);
    assert_eq!(s.base.triggers[0].actions, [TriggerAction::SubmitResults]);
    assert_eq!(s.base.background.as_ref().and_then(|b| b.color.as_ref()).map(|c| c.as_str()), Some("#000132"));
}

#[test]
fn player_settings_resources_and_glossary() {
    let got = imported();
    let p = got.course.player.as_ref().unwrap();
    assert!(!p.show_volume && p.show_seekbar && p.show_resources && !p.show_glossary);
    assert_eq!(p.resources.len(), 1);
    assert_eq!((p.resources[0].title.as_str(), p.resources[0].url.as_ref().map(|u| u.as_str())), ("Docs", Some("https://example.com/docs")));
    assert_eq!((p.glossary[0].term.as_str(), p.glossary[0].definition.as_str()), ("Term", "What it means."));
    assert!(has_note(&got, "resources that are not titled https"));
}

#[test]
fn what_is_not_understood_is_ignored_and_noted() {
    let got = imported();
    assert!(has_note(&got, "mysteryShape objects are not supported"), "{:?}", got.notes);
    assert!(has_note(&got, "freeform drawings with no path"));
    assert!(!got.course.slides().flat_map(|s| s.all_blocks()).any(|b| b.base.name.as_deref() == Some("Mystery")));
}

#[test]
fn uploaded_files_replace_the_placeholders() {
    let mut got = imported();
    let media: BTreeMap<String, String> = got.assets.iter().enumerate().map(|(i, a)| (a.placeholder.clone(), format!("media/real-{i}.bin"))).collect();
    crate::resolve(&mut got.course, &media, &BTreeMap::new()).expect("still valid");
    let json = serde_json::to_string(&got.course).unwrap();
    assert!(!json.contains(crate::PLACEHOLDER_PREFIX));
    assert!(json.contains("media/real-"));
}

#[test]
fn a_missing_file_skips_the_picture_not_the_import() {
    let got = with_files(|f| f.retain(|(p, _)| !p.ends_with(".png"))).unwrap();
    assert!(has_note(&got, "pictures whose file is not in the Storyline file"));
    assert!(welcome(&got.course).all_blocks().iter().all(|b| b.base.name.as_deref() != Some("Logo")));
    assert!(got.course.check().is_ok());
}

#[test]
fn a_cropped_picture_finds_its_edited_copy_among_the_slides_files() {
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<pic g="p2" name="Cropped" assetG="m-lost"><loc l="0" t="0" r="50" b="50"/><crop><rect l="1" t="1" r="9" b="9"/></crop></pic></shapeLst>"#);
        f.push(("story/slides/_rels/slide2.xml.rels".into(), br#"<Relationships><Relationship Type="media" Target="/story/media/RstandInstandIn.png" Id="x"/><Relationship Type="media" Target="/story/media/RpicPicPicPic.png" Id="y"/></Relationships>"#.to_vec()));
        f.push(("story/media/RstandInstandIn.png".into(), b"edited-copy".to_vec()));
    })
    .unwrap();
    let b = block(slide(&got.course, "Second"), "Cropped");
    let BlockKind::Image { src, fit, .. } = &b.kind else { panic!("not an image") };
    assert_eq!(*fit, scormcraft_core::schema::ImageBlockFit::Cover);
    assert_eq!(got.assets.iter().find(|a| a.placeholder == src.as_str()).unwrap().bytes, b"edited-copy");
    assert!(has_note(&got, "edited (cropped or resized) copy"));
}

#[test]
fn the_edited_copy_is_the_one_the_crop_fits_not_the_largest() {
    let png = |w: u32, h: u32, pad: usize| {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.resize(b.len() + pad, 0);
        b
    };
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<pic g="p2" name="Cropped" assetG="m-lost"><loc l="0" t="0" r="50" b="50"/><crop><rect l="0" t="10" r="200" b="100"/></crop></pic></shapeLst>"#);
        f.push(("story/slides/_rels/slide2.xml.rels".into(), br#"<Relationships><Relationship Type="media" Target="/story/media/RtallTallTall.png" Id="x"/><Relationship Type="media" Target="/story/media/RwideWideWide.png" Id="y"/></Relationships>"#.to_vec()));
        f.push(("story/media/RtallTallTall.png".into(), png(90, 200, 900)));
        f.push(("story/media/RwideWideWide.png".into(), png(200, 120, 0)));
    })
    .unwrap();
    let b = block(slide(&got.course, "Second"), "Cropped");
    let BlockKind::Image { src, crop, .. } = &b.kind else { panic!("not an image") };
    assert_eq!(got.assets.iter().find(|a| a.placeholder == src.as_str()).unwrap().bytes, png(200, 120, 0));
    assert!(crop.is_some(), "the crop applies to the copy");
}

#[test]
fn a_slides_own_background_comes_before_its_layouts() {
    let got = with_files(|f| replace(f, "story/slides/slide2.xml", "<shapeLst>", r#"<bg><solidFill><clr><srgbClr val="71A5C5"/></clr></solidFill></bg><shapeLst>"#)).unwrap();
    let colour = slide(&got.course, "Second").base.background.as_ref().and_then(|b| b.color.as_ref()).map(|c| c.as_str().to_owned());
    assert_eq!(colour.as_deref(), Some("#71a5c5"));
}

#[test]
fn a_buttons_words_can_sit_beside_its_shape_and_plain_text_keeps_its_font() {
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<rect g="b9" name="Next"><loc l="0" t="0" r="100" b="40"/><stateLst><state name="Normal"><shapeLst><rect><loc l="0" t="0" r="100" b="40"/></rect><textBox><plain>Next Question</plain></textBox></shapeLst></state></stateLst></rect><textBox g="t9" name="Plain"><loc l="0" t="60" r="200" b="90"/><resize fontNm="Lato (Body)" fontSz="12"/><plain>Answer one</plain></textBox></shapeLst>"#);
    })
    .unwrap();
    let second = slide(&got.course, "Second");
    let BlockKind::Text { content, .. } = &block(second, "Next").kind else { panic!("the label was lost") };
    assert!(serde_json::to_string(content).unwrap().contains("Next Question"));
    let BlockKind::Text { style, .. } = &block(second, "Plain").kind else { panic!("not text") };
    assert_eq!(style.font_family, "Lato");
}

#[test]
fn a_one_line_text_box_stays_on_one_line() {
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<textBox g="t8" name="Short"><loc l="0" t="0" r="115" b="29"/><plain>Checklist item 1</plain></textBox><textBox g="t7" name="Tall"><loc l="0" t="60" r="115" b="200"/><plain>Checklist item 1</plain></textBox></shapeLst>"#);
    })
    .unwrap();
    let overflow = |name: &str| match &block(slide(&got.course, "Second"), name).kind {
        BlockKind::Text { style, .. } => style.overflow,
        _ => panic!("not text"),
    };
    assert_eq!(overflow("Short"), Some(scormcraft_core::schema::TextOverflow::Expand));
    assert_eq!(overflow("Tall"), None);
}

#[test]
fn a_pick_one_interaction_becomes_the_slides_question() {
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<oval g="ch-a" name="A"><loc l="0" t="0" r="30" b="30"/><bG><solidFill><clr><srgbClr val="FF0000"/></clr></solidFill></bG></oval><oval g="ch-b" name="B"><loc l="0" t="40" r="30" b="70"/><bG><solidFill><clr><srgbClr val="FF0000"/></clr></solidFill></bG></oval><freePickOneIntr g="pk"><choices><intrFreeChoice shpG="ch-a"><scoringData correct="true"/></intrFreeChoice><intrFreeChoice shpG="ch-b"><scoringData correct="false"/></intrFreeChoice></choices></freePickOneIntr></shapeLst>"#);
    })
    .unwrap();
    let second = slide(&got.course, "Second");
    let Some(scormcraft_core::schema::FreeformInteraction::PickOne { choices }) = &second.base.freeform_interaction else { panic!("no question") };
    assert_eq!(choices.iter().map(|c| c.correct).collect::<Vec<_>>(), [true, false]);
    assert_eq!(choices[0].block_id, block(second, "A").base.id);
    assert!(!has_note(&got, "freePickOneIntr"));
}

#[test]
fn what_a_state_draws_beside_its_object_is_imported_and_stale_words_are_not() {
    let got = with_files(|f| {
        replace(f, "story/slides/slide2.xml", "</shapeLst>", r#"<textBox g="ck" name="Item"><loc l="100" t="100" r="220" b="130"/><stateLst><state name="Normal"><shapeLst><textBox><loc l="0" t="0" r="120" b="30"/><plain>Item one</plain></textBox><rect name="Box"><loc l="-20" t="4" r="0" b="24"/><bG><solidFill><clr><srgbClr val="FF0000"/></clr></solidFill></bG></rect></shapeLst></state><state name="Visited"><shapeLst><rect><loc l="-20" t="4" r="0" b="24"/></rect><oval name="Tick"><loc l="-18" t="6" r="-2" b="22"/><bG><solidFill><clr><srgbClr val="00FF00"/></clr></solidFill></bG></oval></shapeLst></state></stateLst><plain>Item one</plain></textBox><rect g="st" name="Blank"><loc l="0" t="300" r="100" b="340"/><bG><solidFill><clr><srgbClr val="0000FF"/></clr></solidFill></bG><text>&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text="Leftover"/&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;</text><plain></plain></rect></shapeLst>"#);
    })
    .unwrap();
    let second = slide(&got.course, "Second");
    assert_eq!(block(second, "Box").base.position, scormcraft_core::schema::Position { x: 80.0, y: 104.0 });
    assert_eq!(block(second, "Tick").base.initial_state, "hidden");
    assert!(matches!(block(second, "Blank").kind, BlockKind::Shape { .. }));
}

#[test]
fn a_slide_that_cannot_be_read_is_skipped() {
    let got = with_files(|f| f.iter_mut().find(|(p, _)| p == "story/slides/slide2.xml").unwrap().1 = b"<sld>".to_vec()).unwrap();
    assert!(got.course.slides().all(|s| s.base.name != "Second"));
    assert!(has_note(&got, "could not be read"));
    assert!(got.course.check().is_ok());
    // A jump to the lost slide is dropped rather than left dangling.
    assert!(welcome(&got.course).base.triggers.iter().all(|t| !matches!(t.actions[0], TriggerAction::GoToSlide { .. })));
}

#[test]
fn comparisons_in_conditions_keep_their_operator() {
    let got = with_files(|f| {
        replace(
            f,
            "story/slides/slide2.xml",
            "<trigLst></trigLst>",
            r#"<trigLst><trig><data enabled="true" event="OnStart" action="jumpToSlide" actSubType="next"><slide/></data>
               <condLst><trigCond op="gte" dataType="num" floatVal1="3" varG="v-score"/></condLst></trig></trigLst>"#,
        );
    })
    .unwrap();
    let t = &slide(&got.course, "Second").base.triggers[0];
    assert_eq!(t.actions, [TriggerAction::NextSlide]);
    assert_eq!((t.conditions[0].operator, t.conditions[0].value.clone()), (ComparisonOperator::Ge, ScalarValue::Number(3.0)));
}

#[test]
fn files_that_are_not_stories_are_refused() {
    assert!(matches!(import(b"definitely not a zip"), Err(ImportError::NotAZip(_))));
    assert!(matches!(import(&zip_of(&[("imsmanifest.xml", b"<manifest/>")])), Err(ImportError::NotStoryline)));
    assert!(matches!(import(&zip_of(&[("story/story.xml", b"<nope/>")])), Err(ImportError::BadStory(_))));
    assert!(matches!(import(&vec![0u8; crate::MAX_INPUT_BYTES + 1]), Err(ImportError::TooLarge)));
}

#[test]
fn unsafe_entries_and_relationships_are_refused() {
    let mut files = testing::files();
    files.push(("../evil.txt".into(), b"x".to_vec()));
    assert!(matches!(import(&testing::zip_of_owned(&files)), Err(ImportError::UnsafePath(_))));

    // A relationship that points out of the package finds no slide.
    let err = with_files(|f| {
        let rels = br#"<Relationships><Relationship Type="slide" Target="/../../etc/passwd" Id="R1"/><Relationship Type="slide" Target="/../x.xml" Id="R2"/></Relationships>"#;
        f.iter_mut().find(|(p, _)| p == "story/_rels/story.xml.rels").unwrap().1 = rels.to_vec();
    })
    .unwrap_err();
    assert!(matches!(err, ImportError::Empty), "{err}");
}

#[test]
fn too_many_entries_are_refused() {
    let names: Vec<String> = (0..=crate::archive::MAX_ENTRIES).map(|i| format!("f{i}")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    assert!(matches!(import(&zip_of(&files)), Err(ImportError::Limit("entry count"))));
}

#[test]
fn imported_ids_are_fresh_each_time() {
    let (a, b) = (imported(), imported());
    assert_ne!(a.course.id, b.course.id);
    let ids = |c: &Course| c.slides().map(|s| s.id().clone()).collect::<Vec<Id>>();
    assert_ne!(ids(&a.course), ids(&b.course));
}

// -- bounded nesting and size ---------------------------------------------------------

/// Run on a 2 MB stack (a server worker's), so a walk that followed the
/// file's own depth would abort the whole test run.
fn on_worker_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(2048 * 1024).spawn(f).unwrap().join().unwrap()
}

fn group_chain(n: usize) -> String {
    let mut x = String::new();
    for i in 0..n {
        let parent = if i == 0 { String::new() } else { format!(" parentG=\"gc{}\"", i - 1) };
        x.push_str(&format!("<group g=\"gc{i}\"{parent}><loc l=\"1\" t=\"1\" r=\"9\" b=\"9\"/></group>"));
    }
    x.push_str(&format!("<textBox g=\"leaf\" parentG=\"gc{}\"><loc l=\"1\" t=\"1\" r=\"9\" b=\"9\"/><plain>deep</plain></textBox>", n - 1));
    x
}

#[test]
fn a_long_chain_of_groups_is_flattened_then_cut_off_without_deep_recursion() {
    let zip = {
        let mut files = testing::files();
        replace(&mut files, "story/slides/slide.xml", "<shapeLst>", &format!("<shapeLst>{}", group_chain(2_000)));
        testing::zip_of_owned(&files)
    };
    let got = on_worker_stack(move || import(&zip)).expect("imports, trimmed");
    assert!(got.notes.iter().any(|n| n.contains("nested far too deeply")), "{:?}", got.notes);
    got.course.check().expect("still valid");
}

#[test]
fn xml_nested_past_the_depth_limit_is_refused_cleanly() {
    let zip = {
        let mut files = testing::files();
        let deep = format!("{}{}", "<x>".repeat(5_000), "</x>".repeat(5_000));
        replace(&mut files, "story/slides/slide.xml", "<shapeLst>", &format!("<shapeLst>{deep}"));
        testing::zip_of_owned(&files)
    };
    let got = on_worker_stack(move || import(&zip));
    assert!(matches!(got, Err(ImportError::Limit(_))) || got.is_ok(), "{:?}", got.err());
}

#[test]
fn a_slide_with_a_huge_number_of_elements_is_refused_early() {
    let zip = {
        let mut files = testing::files();
        let many = "<textBox g=\"t\"><loc l=\"1\" t=\"1\" r=\"9\" b=\"9\"/></textBox>".repeat(60_000);
        replace(&mut files, "story/slides/slide.xml", "<shapeLst>", &format!("<shapeLst>{many}"));
        testing::zip_of_owned(&files)
    };
    assert!(matches!(import(&zip), Err(ImportError::Limit(_))));
}

/// Slide 2 with a button (`b2`, at 100,200), a path for it and triggers.
fn with_paths(paths: &str, click: &str, triggers: &str) -> Imported {
    with_files(|f| {
        let body = format!(
            r#"<btn g="b2" name="Mover"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst>{click}</trigLst><stateLst/><loc l="100" t="200" r="200" b="240"/><text/><plain>Go</plain></btn>{paths}</shapeLst>"#
        );
        replace(f, "story/slides/slide2.xml", "</shapeLst>", &body);
        replace(f, "story/slides/slide2.xml", "<trigLst></trigLst>", &format!("<trigLst>{triggers}</trigLst>"));
    })
    .unwrap()
}

const LINE: &str = r#"<linePath g="pa" name="Line Motion Path" shapeG="b2" aniDur="PT2S" reverse="false" autoReverse="false" relativeStart="true" orientShape="true" originLocked="false" easingDir="inOut" easingType="cubic" dir="d">
  <tmCtxLst version="2"><txtTmCtx start="1500" dur="9000" untilEnd="true"/></tmCtxLst><loc l="0" t="0" r="120" b="176"/></linePath>"#;

const MOVE_ON_CLICK: &str = r#"<trig g="m1"><data enabled="true" event="OnClick" action="Move" actSubType="next"><shape/><other motionPathG="pa"/></data><condLst/></trig>"#;

const WHEN_DONE: &str = r#"<trig g="m2"><data enabled="true" event="OnAnimationComplete" action="jumpToSlide" actSubType="next"><slide/><other animationG="pa"/></data><condLst/></trig>"#;

#[test]
fn a_line_path_moves_its_object_when_a_move_trigger_runs_it_and_reports_when_done() {
    let got = with_paths(LINE, MOVE_ON_CLICK, WHEN_DONE);
    let s = slide(&got.course, "Second");
    let b = block(s, "Mover");
    let [m] = b.base.motion_paths.as_slice() else { panic!("{:?}", b.base.motion_paths) };
    assert_eq!(m.kind, scormcraft_core::schema::MotionPathType::Line);
    assert_eq!(m.object_id, b.base.id);
    assert_eq!((m.duration, m.easing, m.relative, m.orient_to_path, m.reverse), (2000.0, Easing::EaseInOut, true, true, false));
    assert_eq!((m.start_position.as_ref().unwrap().x, m.end_position.as_ref().unwrap().y), (0.0, 176.0));
    assert!(m.on_trigger, "a path a Move trigger runs waits for it");
    assert_eq!(m.start_time, None);
    let click = s.base.triggers.iter().find(|t| matches!(t.event, TriggerEvent::Click { .. })).expect("a click trigger");
    assert_eq!(click.actions, [TriggerAction::MoveAlongPath { path_id: m.id.clone() }]);
    let done = s.base.triggers.iter().find(|t| matches!(t.event, TriggerEvent::MotionComplete { .. })).expect("a completion trigger");
    assert_eq!(done.event, TriggerEvent::MotionComplete { path_id: m.id.clone() });
    assert!(!got.notes.iter().any(|n| n.contains("linePath") || n.contains("Move") || n.contains("OnAnimationComplete")), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

#[test]
fn a_path_nothing_triggers_plays_on_the_timeline_from_its_own_start() {
    let got = with_paths(LINE, "", "");
    let m = block(slide(&got.course, "Second"), "Mover").base.motion_paths[0].clone();
    assert!(!m.on_trigger);
    assert_eq!(m.start_time, Some(1500.0));
}

#[test]
fn a_path_that_does_not_start_from_the_object_is_placed_on_the_stage() {
    let abs = LINE.replace(r#"relativeStart="true""#, r#"relativeStart="false""#).replace(r#"reverse="false""#, r#"reverse="true""#);
    let got = with_paths(&abs, "", "");
    let m = block(slide(&got.course, "Second"), "Mover").base.motion_paths[0].clone();
    assert!(!m.relative && m.reverse);
    // From the object's own corner (100, 200) by the path's offsets.
    assert_eq!((m.start_position.as_ref().unwrap().x, m.start_position.as_ref().unwrap().y), (100.0, 200.0));
    assert_eq!((m.end_position.as_ref().unwrap().x, m.end_position.as_ref().unwrap().y), (220.0, 376.0));
}

#[test]
fn a_curved_path_keeps_its_points_across_its_box() {
    let custom = r#"<customPath g="pa" shapeG="b2" aniDur="PT1.5S" relativeStart="false" easingDir="out" pathType="curve">
      <tmCtxLst version="2"><txtTmCtx start="0" dur="4000" untilEnd="true"/></tmCtxLst><loc l="-100" t="-50" r="100" b="50"/>
      <pts><pt x="0.5" y="0.5"/><pt x="0" y="0"/><pt x="1" y="1"/></pts></customPath>"#;
    let got = with_paths(custom, "", "");
    let m = block(slide(&got.course, "Second"), "Mover").base.motion_paths[0].clone();
    assert_eq!(m.kind, scormcraft_core::schema::MotionPathType::Custom);
    assert_eq!(m.easing, Easing::EaseOut);
    assert_eq!(m.duration, 1500.0);
    let at = |p: &scormcraft_core::schema::Position| (p.x, p.y);
    assert_eq!(at(m.start_position.as_ref().unwrap()), (100.0, 200.0));
    assert_eq!(at(&m.points.as_ref().unwrap()[0]), (0.0, 150.0));
    assert_eq!(at(m.end_position.as_ref().unwrap()), (200.0, 250.0));
    assert!(!has_note(&got, "customPath"));
}

#[test]
fn paths_and_moves_that_cannot_be_kept_are_noted() {
    let orphan = LINE.replace(r#"shapeG="b2""#, r#"shapeG="gone""#);
    let got = with_paths(&orphan, MOVE_ON_CLICK, WHEN_DONE);
    assert!(has_note(&got, "motion paths for an object SCORMCraft doesn't have were skipped"), "{:?}", got.notes);
    assert!(has_note(&got, "moves along a path that is not on the slide were skipped"), "{:?}", got.notes);
    assert!(has_note(&got, "OnAnimationComplete"), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

/// Slide 2 with `objects` added after its title.
fn with_objects(objects: &str) -> Imported {
    with_files(|f| replace(f, "story/slides/slide2.xml", "</shapeLst>", &format!("{objects}</shapeLst>"))).unwrap()
}

/// A rectangle on slide 2 that shows for the whole slide, with `effects`.
fn rect_with(name: &str, effects: &str) -> String {
    format!(
        r#"<rect g="{name}" name="{name}"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/>
<bG><solidFill><clr><srgbClr val="112233"/></clr></solidFill><noLine/></bG><loc l="10" t="10" r="110" b="60"/><animEffect>{effects}</animEffect></rect>"#
    )
}

fn effects_of(got: &Imported, name: &str) -> Vec<AnimationType> {
    let s = slide(&got.course, "Second");
    let id = &block(s, name).base.id;
    s.base.timeline.as_ref().map(|t| t.entries.iter().filter(|e| &e.object_id == id).map(|e| e.animation).collect()).unwrap_or_default()
}

#[test]
fn fly_effects_keep_their_direction_in_and_out() {
    let fly = |entr: &str, exit: &str| format!(r#"<entr><fly dir="{entr}" dur="PT1S"/></entr><exit><fly dir="{exit}" dur="PT1S"/></exit>"#);
    let objects = [("Fl", fly("l", "r")), ("Fr", fly("r", "l")), ("Ft", fly("t", "b")), ("Fb", fly("b", "t"))].map(|(n, e)| rect_with(n, &e)).concat();
    let got = with_objects(&objects);
    use AnimationType::*;
    assert_eq!(effects_of(&got, "Fl"), [SlideRight, SlideOutRight]);
    assert_eq!(effects_of(&got, "Fr"), [SlideLeft, SlideOutLeft]);
    assert_eq!(effects_of(&got, "Ft"), [SlideDown, SlideOutDown]);
    assert_eq!(effects_of(&got, "Fb"), [SlideUp, SlideOutUp]);
    assert!(!has_note(&got, "effect \"fly\""), "{:?}", got.notes);
}

#[test]
fn spin_grow_and_emphasis_effects_map_to_the_closest_effect() {
    let e = |entr: &str, exit: &str| format!(r#"<entr><{entr} dur="PT1S"/></entr><exit><{exit} dur="PT1S"/></exit>"#);
    let objects = [
        ("A", e("spinGrow", "spinGrow")),
        ("B", e("growShrink", "growShrink")),
        ("C", e("growTurn", "growTurn")),
        ("D", e("shpMask", "shpMask")),
        ("E", e("spin", "fade")),
        ("F", e("growEmphasisAnimation", "shakeEmphasisAnimation")),
    ]
    .map(|(n, x)| rect_with(n, &x))
    .concat();
    let got = with_objects(&objects);
    use AnimationType::*;
    assert_eq!(effects_of(&got, "A"), [SpinIn, SpinOut]);
    assert_eq!(effects_of(&got, "B"), [Grow, Shrink]);
    assert_eq!(effects_of(&got, "C"), [SpinIn, SpinOut]);
    assert_eq!(effects_of(&got, "D"), [ZoomIn, ZoomOut]);
    assert_eq!(effects_of(&got, "E"), [SpinIn, FadeOut]);
    assert_eq!(effects_of(&got, "F"), [Pulse, Shake]);
    assert!(!has_note(&got, "has no match"), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

#[test]
fn an_effect_with_no_match_is_still_noted() {
    let got = with_objects(&rect_with("Odd", r#"<entr><mystery dur="PT1S"/></entr>"#));
    assert!(has_note(&got, "entrance effect \"mystery\" has no match"), "{:?}", got.notes);
}

fn shape_xml(tag: &str, geom: &str, text: &str) -> String {
    format!(
        r#"<{tag} g="{tag}" name="Shape"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/>
<bG><solidFill><clr><srgbClr val="445566"/></clr></solidFill><solidLine><clr><srgbClr val="000000"/></clr></solidLine><lineStyle w="2"/></bG>
<loc l="100" t="200" r="300" b="300"/>{geom}<text/><plain>{text}</plain></{tag}>"#
    )
}

#[test]
fn preset_shapes_without_text_become_filled_and_lined_drawings() {
    for tag in ["star", "parallelogram", "roundSameSideCorner", "hexagon", "rectCallout"] {
        let got = with_objects(&shape_xml(tag, "", ""));
        let b = block(slide(&got.course, "Second"), "Shape");
        let BlockKind::Svg { markup: Some(m), .. } = &b.kind else { panic!("{tag}: {:?}", b.kind) };
        assert!(m.contains("<path d=\"M") && m.contains("fill=\"#445566\"") && m.contains("stroke=\"#000000\""), "{tag}: {m}");
        assert!(!has_note(&got, &format!("{tag} objects are not supported")), "{tag}: {:?}", got.notes);
        assert!(got.course.check().is_ok(), "{tag}");
    }
}

#[test]
fn a_callout_with_text_keeps_its_tail_outside_the_object() {
    let geom = r#"<prstGeom><roundRectCallout vertexSet="true" showV="true"><v x="0.5" y="1.5"/></roundRectCallout></prstGeom>"#;
    let got = with_objects(&shape_xml("roundRectCallout", geom, "Hello"));
    let g = block(slide(&got.course, "Second"), "Shape");
    // The object is 200 by 100; the tail ends 50 below it, so the block is taller.
    assert_eq!((g.base.position.x, g.base.position.y, g.base.size.width, g.base.size.height), (100.0, 200.0, 200.0, 150.0));
    // It has a line, so it's the outline drawn whole with the words over it.
    let BlockKind::Group { children } = &g.kind else { panic!("not a group: {:?}", g.kind) };
    let BlockKind::Svg { markup: Some(m), .. } = &children[0].kind else { panic!("{:?}", children[0].kind) };
    assert!(m.contains("L100 150L") && m.contains("fill=\"#445566\"") && m.contains("stroke=\"#000000\""), "{m}");
    let b = &children[1];
    let BlockKind::Text { style, .. } = &b.kind else { panic!("not text") };
    assert_eq!((b.base.position.x, b.base.position.y), (0.0, 0.0));
    assert_eq!(style.inset.map(|i| i.bottom), Some(50.0), "the words stay in the body");
    assert!(matches!(&b.base.clip, Some(scormcraft_core::schema::ClipPath::Path { d }) if d.contains("L100 150L")), "{:?}", b.base.clip);
    assert_eq!(b.base.fill.as_ref().map(|c| c.as_str()), Some("transparent"), "the outline paints the fill");
    assert!(!has_note(&got, "outlines of shapes"), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

#[test]
fn a_character_is_a_picture() {
    let char_xml = r#"<char g="ch" name="Character" assetG="m-pic"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><loc l="20" t="20" r="120" b="220"/></char>"#;
    let got = with_objects(char_xml);
    assert!(matches!(block(slide(&got.course, "Second"), "Character").kind, BlockKind::Image { .. }));
    let lost = with_objects(&char_xml.replace("m-pic", "m-gone"));
    assert!(has_note(&lost, "characters whose picture is not in the Storyline file were skipped"), "{:?}", lost.notes);
}

#[test]
fn a_hotspot_is_an_invisible_clickable_block_that_keeps_its_triggers() {
    let spot = |tag: &str, name: &str| {
        format!(
            r#"<{tag} g="{tag}" name="{name}"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst>
<trigLst><trig g="ht"><data enabled="true" event="OnClick" action="jumpToSlide" actSubType="spec"><slide jumpG="s1"/></data><condLst/></trig></trigLst>
<stateLst/><loc l="50" t="60" r="250" b="160"/></{tag}>"#
        )
    };
    let got = with_objects(&[spot("clkAreaRect", "Spot"), spot("clkAreaOval", "Round")].concat());
    let s = slide(&got.course, "Second");
    let b = block(s, "Spot");
    assert!(matches!(b.kind, BlockKind::Hotspot { shape: scormcraft_core::schema::HotspotShape::Rectangle, .. }), "{:?}", b.kind);
    assert_eq!((b.base.position.x, b.base.position.y, b.base.size.width, b.base.size.height), (50.0, 60.0, 200.0, 100.0));
    assert!(b.base.fill.is_none() && b.base.border.is_none());
    let click = s.base.triggers.iter().find(|t| matches!(&t.event, TriggerEvent::Click { target_id } if target_id == &b.base.id)).expect("the click trigger is kept");
    assert!(matches!(click.actions.as_slice(), [TriggerAction::GoToSlide { .. }]), "{:?}", click.actions);
    assert!(matches!(block(s, "Round").kind, BlockKind::Hotspot { shape: scormcraft_core::schema::HotspotShape::Circle, .. }));
    assert!(!has_note(&got, "clkArea"), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

#[test]
fn a_slider_keeps_its_variable_range_and_step() {
    let slider = |var: &str| {
        format!(
            r#"<slider g="sl" name="Slide it" varG="{var}"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/>
<loc l="20" t="400" r="220" b="440"/><track start="1" end="5"><bg/></track><ticks step="2" style="none"/></slider>"#
        )
    };
    let got = with_objects(&slider("v-score"));
    let b = block(slide(&got.course, "Second"), "Slide it");
    let BlockKind::Slider { min, max, step, variable_id, .. } = &b.kind else { panic!("not a slider") };
    assert_eq!((*min, *max, *step), (1.0, 5.0, 2.0));
    let score = got.course.variables.iter().find(|v| v.name == "Score").expect("the variable").id.clone();
    assert_eq!(variable_id.as_ref(), Some(&score));
    assert!(got.course.check().is_ok());
    let text_var = with_objects(&slider("v-name"));
    assert!(has_note(&text_var, "sliders that are not bound to a number variable were skipped"), "{:?}", text_var.notes);
}

// ---------------------------------------------------------------------------
// Look: colours, theme, fonts, pictures, groups, buttons, markers
// ---------------------------------------------------------------------------

/// Set a file of the synthetic story, adding it if it isn't there.
fn put(files: &mut Vec<(String, Vec<u8>)>, path: &str, bytes: &[u8]) {
    match files.iter_mut().find(|(p, _)| p == path) {
        Some(f) => f.1 = bytes.to_vec(),
        None => files.push((path.to_owned(), bytes.to_vec())),
    }
}

/// A shape on slide 2 filled with `clr`'s contents.
fn filled(name: &str, clr: &str) -> String {
    format!(
        r#"<rect g="{name}" name="{name}"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/>
<bG><solidFill><clr>{clr}</clr></solidFill><noLine/></bG><loc l="10" t="10" r="110" b="60"/></rect>"#
    )
}

fn fill_of(got: &Imported, name: &str) -> String {
    block(slide(&got.course, "Second"), name).base.fill.as_ref().map(|c| c.as_str().to_owned()).expect("a fill")
}

#[test]
fn colour_transforms_are_applied() {
    let got = with_objects(
        &[
            filled("Plain", r#"<schemeClr val="accent1"/>"#),
            filled("Darker", r#"<schemeClr val="accent1"/><lumMod val="75000"/>"#),
            filled("Lighter", r#"<schemeClr val="accent1"/><lumMod val="60000"/><lumOff val="40000"/>"#),
            filled("Tinted", r#"<srgbClr val="000000"/><tint val="50000"/>"#),
            filled("Shaded", r#"<srgbClr val="FFFFFF"/><shade val="50000"/>"#),
            filled("Clear", r#"<srgbClr val="4472C4"/><lumMod val="75000"/><alpha val="50000"/>"#),
        ]
        .concat(),
    );
    // Office's own accent 1 (the file has no master colours) and its "darker 25%" and "lighter 40%".
    assert_eq!(fill_of(&got, "Plain"), "#4472c4");
    assert_eq!(fill_of(&got, "Darker"), "#2f5597");
    assert_eq!(fill_of(&got, "Lighter"), "#8faadc");
    assert_eq!(fill_of(&got, "Tinted"), "#bcbcbc");
    assert_eq!(fill_of(&got, "Shaded"), "#bcbcbc");
    assert_eq!(fill_of(&got, "Clear"), "rgba(47,85,151,0.5)");
}

const MASTER_ONE: &str = r#"<master g="m1"><clrLst><dk1><srgbClr val="171717"/></dk1><lt1><srgbClr val="FFFFFF"/></lt1><dk2><srgbClr val="000033"/></dk2><lt2><srgbClr val="F4F4F4"/></lt2>
<accent1><srgbClr val="29B494"/></accent1><accent2><srgbClr val="000033"/></accent2><correct><srgbClr val="275114"/></correct></clrLst><fonts name="MRT" major="Montserrat Medium" minor="Montserrat"/></master>"#;
const MASTER_TWO: &str = r#"<master g="m2"><clrLst><dk1><srgbClr val="000000"/></dk1><lt1><srgbClr val="FFFFFF"/></lt1><accent1><srgbClr val="4F81BD"/></accent1></clrLst><fonts name="Office" major="Century Gothic" minor="Century Gothic"/></master>"#;
const LAYOUT_TWO: &str = r#"<layout g="lay2-g" internalG="lay2" showMasterSp="true"><bg><solidFill><clr><schemeClr val="lt1"/></clr></solidFill></bg><shapeLst>
  <rect g="lay2-mark" name="Layer mark"><trigLst/><stateLst/><bG><solidFill><clr><schemeClr val="accent1"/></clr></solidFill><noLine/></bG><loc l="0" t="0" r="10" b="540"/></rect>
</shapeLst></layout>"#;
const RELS_ONE: &str = r#"<Relationships><Relationship Type="slideLayout" Target="/story/slideLayouts/slideLayout.xml" Id="l1"/></Relationships>"#;
const RELS_TWO: &str = r#"<Relationships><Relationship Type="slideLayout" Target="/story/slideLayouts/slideLayout2.xml" Id="l2"/></Relationships>"#;

/// The synthetic story with two masters: the slides' (green) and one a layer
/// of slide 2 is built on (blue), with `objects` on slide 2 and `layer_objects` on that layer.
fn with_masters(objects: &str, layer_objects: &str) -> Imported {
    with_files(|f| {
        put(f, "story/slideMasters/slideMaster.xml", MASTER_ONE.as_bytes());
        put(f, "story/slideMasters/slideMaster2.xml", MASTER_TWO.as_bytes());
        put(f, "story/slideMasters/_rels/slideMaster.xml.rels", RELS_ONE.as_bytes());
        put(f, "story/slideMasters/_rels/slideMaster2.xml.rels", RELS_TWO.as_bytes());
        put(f, "story/slideLayouts/slideLayout2.xml", LAYOUT_TWO.as_bytes());
        put(f, "story/theme/theme.xml", br#"<theme g="t" name="Clean"/>"#);
        replace(f, "story/slides/slide2.xml", "<sldLayerLst></sldLayerLst>", &format!(r#"<sldLayerLst><sldLayer g="own" name="Own" layoutG="lay2"><shapeLst>{layer_objects}</shapeLst></sldLayer></sldLayerLst>"#));
        replace(f, "story/slides/slide2.xml", "</shapeLst>\n  <sldLayerLst>", &format!("{objects}</shapeLst>\n  <sldLayerLst>"));
    })
    .unwrap()
}

#[test]
fn the_masters_colours_and_fonts_become_the_course_theme() {
    let got = with_masters(&filled("Linked", r#"<schemeClr val="accent1"/>"#), "");
    let t = &got.course.theme;
    assert_eq!(t.name, "Clean");
    assert_eq!((t.colors.primary.as_str(), t.colors.text.as_str(), t.colors.background.as_str(), t.colors.success.as_str()), ("#29b494", "#171717", "#ffffff", "#275114"));
    assert_eq!(t.colors.palette.get("accent1").map(|c| c.as_str()), Some("#29b494"));
    assert_eq!(t.colors.palette.get("dk2").map(|c| c.as_str()), Some("#000033"));
    assert_eq!((t.fonts.heading.as_str(), t.fonts.body.as_str()), ("Montserrat Medium", "Montserrat"));
    assert!(got.course.check().is_ok());
    // Colours that come from the theme stay the theme's.
    assert_eq!(fill_of(&got, "Linked"), "var(--pd-accent1)");
    // The theme's fonts have their files.
    assert!(got.course.fonts.values().any(|f| f.family == "Montserrat Medium"));
}

#[test]
fn a_changed_theme_colour_is_a_fixed_colour() {
    let got = with_masters(&[filled("Darker", r#"<schemeClr val="accent1"/><lumMod val="75000"/>"#), filled("Half", r#"<schemeClr val="accent1"/><alpha val="50000"/>"#)].concat(), "");
    assert_eq!(fill_of(&got, "Darker"), "#1f876f", "the master's accent, darkened");
    assert_eq!(fill_of(&got, "Half"), "rgba(41,180,148,0.5)");
}

#[test]
fn a_layer_takes_the_theme_of_its_own_layout_and_shows_that_layouts_objects() {
    let own = r#"<textBox g="lt" name="Layer text"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidFill><clr><schemeClr val="accent1"/></clr></solidFill><noLine/></bG><loc l="10" t="10" r="200" b="60"/><text/><plain>Hi</plain></textBox>"#;
    let got = with_masters("", own);
    let layer = &slide(&got.course, "Second").base.layers[0];
    let text = layer.blocks.iter().find(|b| b.base.name.as_deref() == Some("Layer text")).expect("the layer's text");
    // The layer's master is blue, not the slides' green: its colour is fixed, not the theme's.
    assert_eq!(text.base.fill.as_ref().map(|c| c.as_str()), Some("#4f81bd"));
    let mark = layer.blocks.iter().find(|b| b.base.name.as_deref() == Some("Layer mark")).expect("the layout's object");
    assert!(mark.base.locked);
    assert!(mark.base.layer_order < text.base.layer_order, "behind the layer's own");
    assert!(got.course.check().is_ok());
}

#[test]
fn fonts_that_are_not_shipped_are_served_by_the_closest_open_font() {
    let text = r##"<textBox g="cg" name="Gothic"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><noFill/></bG><loc l="10" t="10" r="200" b="60"/><text>&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text="Hi"&gt;&lt;Style FontFamily="Century Gothic" FontSize="18" FontIsBold="True" FontIsItalic="True"/&gt;&lt;/Span&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;</text><plain>Hi</plain></textBox>"##;
    let got = with_objects(text);
    let b = block(slide(&got.course, "Second"), "Gothic");
    let BlockKind::Text { style, .. } = &b.kind else { panic!("not text") };
    assert_eq!(style.font_family, "Century Gothic", "the course keeps the name the author chose");
    assert_eq!((style.font_weight, style.font_style), (scormcraft_core::schema::FontWeight::W700, scormcraft_core::schema::FontStyle::Italic));
    let entries: Vec<_> = got.course.fonts.values().filter(|f| f.family == "Century Gothic").collect();
    assert_eq!(entries.len(), 2, "upright and italic");
    assert!(has_note(&got, "Century Gothic with Montserrat"), "{:?}", got.notes);
    let nowhere = with_objects(&text.replace("Century Gothic", "Zapfino Linotype"));
    assert!(has_note(&nowhere, "no open replacement") && has_note(&nowhere, "Zapfino Linotype"), "{:?}", nowhere.notes);
}

/// A PNG's signature and header, `w` by `h`: enough to read its size.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
}

/// Slide 2 with `pics` that show a 2048 by 1366 picture.
fn with_big_picture(pics: &str) -> Imported {
    let file = png(2048, 1366);
    with_files(|f| {
        replace(f, "story/story.xml", r#"<media g="m-lost" type="Png" displayName="lost.png" bytes="99999"/>"#, &format!(r#"<media g="m-big" type="Png" displayName="big.png" bytes="{}"/>"#, file.len()));
        f.push(("story/media/RbigBigBigBig.png".into(), file));
        replace(f, "story/slides/slide2.xml", "</shapeLst>", &format!("{pics}</shapeLst>"));
    })
    .unwrap()
}

fn pic(name: &str, loc: [f64; 4], crop: &str) -> String {
    let [l, t, r, b] = loc;
    format!(r#"<pic g="{name}" name="{name}" assetG="m-big"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><loc l="{l}" t="{t}" r="{r}" b="{b}"/>{crop}</pic>"#)
}

#[test]
fn a_cropped_picture_shows_the_part_the_crop_names() {
    // A fifth of a 2048 by 1366 picture, a twelfth down, scaled by 0.625 into a 256 by 720 box.
    let got = with_big_picture(&pic("Panel", [0.0, 0.0, 256.0, 720.0], r#"<crop scaleX="0.625" scaleY="0.6251526"><rect l="409.6" t="106.64" r="819.2" b="1258.36"/></crop>"#));
    let b = block(slide(&got.course, "Second"), "Panel");
    let BlockKind::Image { crop, fit, .. } = &b.kind else { panic!("not an image") };
    let c = crop.expect("the crop is kept");
    assert_eq!(*fit, scormcraft_core::schema::ImageBlockFit::Fill);
    assert!((c.x - 0.2).abs() < 1e-4 && (c.width - 0.2).abs() < 1e-4, "{c:?}");
    assert!((c.y - 0.0781).abs() < 1e-3 && (c.height - 0.8438).abs() < 1e-3, "{c:?}");
    assert!(!b.base.flip_h && !b.base.flip_v);
    assert_eq!((b.base.size.width, b.base.size.height), (256.0, 720.0));
    assert!(got.course.check().is_ok());
}

#[test]
fn a_mirrored_picture_is_flipped_whether_the_crop_or_the_box_says_so() {
    let by_scale = with_big_picture(&pic("A", [0.0, 0.0, 256.0, 720.0], r#"<crop scaleX="-0.625" scaleY="0.625"><rect l="0" t="0" r="409.6" b="1152"/></crop>"#));
    assert!(block(slide(&by_scale.course, "Second"), "A").base.flip_h);
    // Written from right to left: the box is still where it was.
    let by_box = with_big_picture(&pic("B", [300.0, 100.0, 100.0, 300.0], ""));
    let b = block(slide(&by_box.course, "Second"), "B");
    assert!(b.base.flip_h && !b.base.flip_v);
    assert_eq!((b.base.position.x, b.base.position.y, b.base.size.width, b.base.size.height), (100.0, 100.0, 200.0, 200.0));
}

#[test]
fn a_crop_that_does_not_fit_the_file_is_left_to_the_edited_copy() {
    // The rectangle runs past a 2048 by 1366 picture: the file is already the cropped copy.
    let got = with_big_picture(&pic("Copy", [0.0, 0.0, 100.0, 100.0], r#"<crop scaleX="1" scaleY="1"><rect l="0" t="0" r="4000" b="3000"/></crop>"#));
    let BlockKind::Image { crop, fit, .. } = &block(slide(&got.course, "Second"), "Copy").kind else { panic!("not an image") };
    assert!(crop.is_none());
    assert_eq!(*fit, scormcraft_core::schema::ImageBlockFit::Cover);
}

#[test]
fn nested_groups_place_every_object_where_the_file_says() {
    let xml = r#"<group g="ga" name="Outer"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><loc l="100" t="100" r="400" b="300"/></group>
<group g="gb" parentG="ga" name="Inner"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><loc l="120.5" t="110.25" r="380" b="290"/></group>
<rect g="gc" parentG="gb" name="Mark"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="112233"/></clr></solidFill></bG><loc l="130.5" t="150.25" r="230.5" b="180.25"/></rect>"#;
    let got = with_objects(xml);
    let s = slide(&got.course, "Second");
    let outer = block(s, "Outer");
    assert_eq!((outer.base.position.x, outer.base.position.y, outer.base.size.width, outer.base.size.height), (100.0, 100.0, 300.0, 200.0));
    let BlockKind::Group { children } = &outer.kind else { panic!("not a group") };
    let inner = &children[0];
    assert_eq!((inner.base.position.x, inner.base.position.y), (20.5, 10.25));
    let BlockKind::Group { children } = &inner.kind else { panic!("not a group") };
    let mark = &children[0];
    assert_eq!((mark.base.position.x, mark.base.position.y, mark.base.size.width, mark.base.size.height), (10.0, 40.0, 100.0, 30.0));
    // Added up through the groups, it is where the XML put it.
    assert_eq!((100.0 + 20.5 + mark.base.position.x, 100.0 + 10.25 + mark.base.position.y), (130.5, 150.25));
}

#[test]
fn buttons_keep_their_corners_and_state_colours() {
    let btn = |style: &str, geom: &str| {
        format!(
            r#"<btn g="b-{style}" name="Btn {style}" initState="Normal"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/>
<stateLst>
  <state name="Normal"><shapeLst><btn style="{style}"><bG><solidFill><clr><srgbClr val="29B494"/></clr></solidFill><solidLine><clr><srgbClr val="000000"/></clr></solidLine><lineStyle w="1"/></bG>{geom}<text/><plain>Go</plain></btn></shapeLst></state>
  <state name="Hover"><shapeLst><btn style="{style}"><bG><solidFill><clr><srgbClr val="FF0000"/></clr></solidFill><solidLine><clr><srgbClr val="00FF00"/></clr></solidLine><lineStyle w="1"/></bG><text/><plain>Go</plain></btn></shapeLst></state>
</stateLst>
<loc l="20" t="20" r="220" b="70"/><text/><plain>Go</plain></btn>"#
        )
    };
    let got = with_objects(&[btn("pill1", ""), btn("rectFlat", ""), btn("round", r#"<prstGeom><roundRect radius="0.2"/></prstGeom>"#)].concat());
    let s = slide(&got.course, "Second");
    let radius = |n: &str| block(s, n).base.border.as_ref().map(|b| b.radius);
    assert_eq!(radius("Btn pill1"), Some(25.0), "round at both ends");
    assert_eq!(radius("Btn rectFlat"), Some(0.0));
    assert_eq!(radius("Btn round"), Some(10.0), "a fifth of the short side");
    let hover = block(s, "Btn pill1").base.states.iter().find(|st| st.name == "hover").expect("the hover state");
    let o = hover.overrides.as_ref().expect("what differs");
    assert_eq!((o["fill"].as_str(), o["borderColor"].as_str()), (Some("#ff0000"), Some("#00ff00")));
    assert!(got.course.check().is_ok());
}

#[test]
fn a_marker_keeps_where_its_label_sits_and_its_icon() {
    let marker = |pos: &str, picto: &str| {
        format!(
            r#"<marker g="mk" name="Marker"><tmCtxLst><txtTmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><noFill/></bG><loc l="40" t="50" r="68" b="78"/>
<markerProps pos="{pos}" picto="{picto}"><ttlShp><plain>Title</plain></ttlShp><descShp><plain>Body</plain></descShp></markerProps></marker>"#
        )
    };
    let got = with_objects(&marker("tr", "Info1"));
    let b = block(slide(&got.course, "Second"), "Marker");
    let BlockKind::Marker { popup_position, icon, .. } = &b.kind else { panic!("not a marker") };
    assert_eq!((*popup_position, *icon), (scormcraft_core::schema::PopupPosition::Top, scormcraft_core::schema::MarkerIcon::Info));
    assert_eq!((b.base.position.x, b.base.position.y, b.base.size.width, b.base.size.height), (40.0, 50.0, 28.0, 28.0));
    let got = with_objects(&marker("bl", "ArrowDown1"));
    let BlockKind::Marker { popup_position, icon, .. } = &block(slide(&got.course, "Second"), "Marker").kind else { panic!("not a marker") };
    assert_eq!((*popup_position, *icon), (scormcraft_core::schema::PopupPosition::Bottom, scormcraft_core::schema::MarkerIcon::Pin));
}

#[test]
fn a_button_with_only_an_icon_shows_the_icon() {
    let icon = r#"<plain></plain><pict val="Plus" align="def"><clr><srgbClr val="FFFFFF"/></clr></pict>"#;
    let got = with_files(|f| replace(f, "story/slides/slide.xml", "<plain>Start</plain>", icon)).unwrap();
    let b = block(welcome(&got.course), "Button");
    let BlockKind::Button { label, style: Some(style), .. } = &b.kind else { panic!("not a button") };
    assert_eq!(label.get("en-US"), Some("+"));
    assert_eq!((style.color.as_str(), style.font_size), ("#ffffff", 24.0), "the icon's colour, 60% of the 40px-high button");
    assert_eq!((style.text_align, style.vertical_align), (scormcraft_core::schema::TextAlign::Center, scormcraft_core::schema::VerticalAlign::Center));
}

#[test]
fn a_layer_that_says_top_false_leaves_the_others_showing() {
    let got = with_files(|f| replace(f, "story/slides/slide.xml", r#"name="Popup" modal="true""#, r#"name="Popup" top="false" modal="true""#)).unwrap();
    assert!(!welcome(&got.course).base.layers[0].hide_other_layers);
}

#[test]
fn a_copied_button_keeps_the_bold_of_its_stale_formatted_copy() {
    // Its formatted copy still holds the words of the button it was copied
    // from; its own words say only their colour.
    let raw = r##"<text>&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text="Start"&gt;&lt;Style ForegroundColor="#FFFFFF"/&gt;&lt;/Span&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;</text><fmtText>&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text="Other button"&gt;&lt;Style FontIsBold="True"/&gt;&lt;/Span&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;</fmtText><plain>Start</plain>"##;
    let got = with_files(|f| replace(f, "story/slides/slide.xml", "<text/><plain>Start</plain>", raw)).unwrap();
    let b = block(welcome(&got.course), "Button");
    let BlockKind::Button { label, style: Some(style), .. } = &b.kind else { panic!("not a button") };
    assert_eq!(label.get("en-US"), Some("Start"), "its own words");
    assert_eq!(style.font_weight, scormcraft_core::schema::FontWeight::W700);
    assert_eq!(style.vertical_align, scormcraft_core::schema::VerticalAlign::Center, "a button centres its label");
}

#[test]
fn leading_spaces_that_make_room_for_a_buttons_picture_stay() {
    let got = with_files(|f| replace(f, "story/slides/slide.xml", "<text/><plain>Start</plain>", r#"<text>&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text="    Start"/&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;</text><plain>    Start</plain>"#)).unwrap();
    let b = block(welcome(&got.course), "Button");
    let BlockKind::Button { label, .. } = &b.kind else { panic!("not a button") };
    assert_eq!(label.get("en-US"), Some("\u{a0}\u{a0}\u{a0}\u{a0}Start"));
}

#[test]
fn a_groups_children_stack_in_z_order_not_file_order() {
    // The picture is written before the group's background but stacks over it.
    let xml = r#"<group g="gp" name="Panel" zOrder="5"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><loc l="100" t="100" r="400" b="400"/></group>
<rect g="top" parentG="gp" name="Caption" zOrder="2"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="445566"/></clr></solidFill></bG><loc l="100" t="300" r="400" b="400"/></rect>
<rect g="mid" parentG="gp" name="Photo" zOrder="1"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="778899"/></clr></solidFill></bG><loc l="100" t="100" r="400" b="250"/></rect>
<rect g="bot" parentG="gp" name="Background" zOrder="0"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidFill><clr><srgbClr val="112233"/></clr></solidFill></bG><loc l="100" t="100" r="400" b="400"/></rect>"#;
    let got = with_objects(xml);
    let BlockKind::Group { children } = &block(slide(&got.course, "Second"), "Panel").kind else { panic!("not a group") };
    let order: Vec<_> = children.iter().map(|c| (c.base.name.as_deref().unwrap_or_default(), c.base.layer_order)).collect();
    assert_eq!(order, [("Background", 0), ("Photo", 1), ("Caption", 2)]);
}

#[test]
fn lines_run_between_their_corners_at_their_angle() {
    let line = |name: &str, loc: &str| {
        format!(
            r#"<line g="{name}" name="{name}"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst/><bG><solidLine><clr><srgbClr val="E6CCB1"/></clr></solidLine><lineStyle w="2"/></bG><loc {loc}/></line>"#
        )
    };
    let xml = [line("Down", r#"l="73.75" t="359" r="73.75" b="550""#), line("Across", r#"l="100" t="50" r="300" b="50""#), line("Slope", r#"l="0" t="0" r="30" b="40""#)].join("\n");
    let got = with_objects(&xml);
    let s = slide(&got.course, "Second");
    let geo = |n: &str| {
        let b = &block(s, n).base;
        (b.position.x, b.position.y, b.size.width, b.size.height, b.rotation)
    };
    // 191 long, turned upright about its midpoint (73.75, 454.5).
    assert_eq!(geo("Down"), (-21.75, 452.5, 191.0, 4.0, 90.0));
    assert_eq!(geo("Across"), (100.0, 48.0, 200.0, 4.0, 0.0));
    let (x, y, w, h, r) = geo("Slope");
    assert_eq!((x, y, w, h), (-10.0, 18.0, 50.0, 4.0));
    assert!((r - 53.13).abs() < 0.01, "{r}");
}

#[test]
fn a_state_drawn_as_a_picture_shows_it_as_the_background() {
    // A menu tile: a coloured rectangle whose Hover state is a photo filling
    // it, with a band drawn over the photo.
    let tile = |name: &str, pic_loc: &str| {
        format!(
            r#"<rect g="{name}" name="{name}" initState="Normal"><tmCtxLst><tmCtx start="0" dur="0" untilEnd="true"/></tmCtxLst><trigLst/><stateLst>
<state name="Normal"><shapeLst><rect name="{name}"><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="0" t="0" r="256" b="720"/></rect></shapeLst></state>
<state name="Hover"><shapeLst><pic name="Photo" assetG="m-pic"><bG><noFill/></bG><loc {pic_loc}/></pic><rect name="Band"><bG><solidFill><clr><srgbClr val="000000"/></clr></solidFill></bG><loc l="22" t="332" r="233" b="387"/></rect></shapeLst></state>
</stateLst><bG><solidFill><clr><srgbClr val="6F5FB0"/></clr></solidFill></bG><loc l="256" t="0" r="512" b="720"/></rect>"#
        )
    };
    let got = with_objects(&[tile("Full", r#"l="0" t="0" r="256" b="720""#), tile("Corner", r#"l="0" t="0" r="100" b="100""#)].concat());
    let s = slide(&got.course, "Second");
    let hover = |n: &str| block(s, n).base.states.iter().find(|st| st.name == "hover").cloned().expect("a hover state");
    let full = hover("Full").overrides.expect("overrides");
    let bg = full.get("background").expect("the photo");
    assert_eq!((bg["kind"].as_str(), bg["fit"].as_str()), (Some("image"), Some("cover")));
    assert!(bg["src"].as_str().is_some_and(|s| !s.is_empty()), "{bg}");
    assert!(!full.contains_key("fill"), "the photo, not the band's colour: {full:?}");
    // A picture over a corner can't be the state's look.
    assert!(hover("Corner").overrides.is_none_or(|o| !o.contains_key("background")));
    assert!(has_note(&got, "pictures a state draws over part of its object were skipped"), "{:?}", got.notes);
    assert!(got.course.check().is_ok());
}

#[test]
fn a_layout_copied_onto_many_slides_and_layers_is_bounded() {
    // A layout of 400 objects, and slides that each declare 50 layers built on it.
    let objects: String = (0..400).map(|i| format!(r#"<rect g="lo{i}" name="Layout {i}"><trigLst/><stateLst/><loc l="0" t="0" r="10" b="10"/></rect>"#)).collect();
    let layout =
        format!(r#"<layout g="lay-g" internalG="lay1"><shapeLst>{objects}</shapeLst></layout>"#);
    let layers: String = (0..40)
        .map(|i| {
            format!(r#"<sldLayer g="ly{i}" name="L{i}" layoutG="lay1"><shapeLst/></sldLayer>"#)
        })
        .collect();
    let got = with_files(|f| {
        f.iter_mut()
            .find(|(p, _)| p == "story/slideLayouts/slideLayout.xml")
            .unwrap()
            .1 = layout.into_bytes();
        for p in [
            "story/slides/slide.xml",
            "story/slides/slide2.xml",
            "story/slides/slide3.xml",
            "story/slides/slide4.xml",
        ] {
            let f = f.iter_mut().find(|(n, _)| n == p).unwrap();
            let text = String::from_utf8(f.1.clone())
                .unwrap()
                .replace("</sldLayerLst>", &format!("{layers}</sldLayerLst>"));
            f.1 = text.into_bytes();
        }
    })
    .unwrap();
    let blocks: usize = got
        .course
        .slides()
        .map(|s| s.base.blocks.len() + s.base.layers.iter().map(|l| l.blocks.len()).sum::<usize>())
        .sum();
    assert!(
        blocks <= crate::ctx::MAX_LAYOUT_COPIES + 200,
        "{blocks} blocks"
    );
    assert!(
        has_note(&got, "limit for objects copied from layouts"),
        "{:?}",
        got.notes
    );
    // A normal course is untouched: the first slide still shows its layout's objects.
    assert!(!welcome(&got.course).base.blocks.is_empty());
}

#[test]
fn heavy_layout_objects_are_limited_by_their_size_not_only_their_number() {
    // 100 objects of 4,000 characters each: 400 KB a copy, on 4 slides and 200 layers.
    let text = "word ".repeat(800);
    let objects: String = (0..100).map(|i| format!(r#"<rect g="lo{i}" name="Layout {i}"><trigLst/><stateLst/><loc l="0" t="0" r="10" b="10"/><plain>{text}</plain></rect>"#)).collect();
    let layout = format!(r#"<layout g="lay-g" internalG="lay1"><shapeLst>{objects}</shapeLst></layout>"#);
    let layers: String = (0..50).map(|i| format!(r#"<sldLayer g="ly{i}" name="L{i}" layoutG="lay1"><shapeLst/></sldLayer>"#)).collect();
    let got = with_files(|f| {
        f.iter_mut().find(|(p, _)| p == "story/slideLayouts/slideLayout.xml").unwrap().1 = layout.into_bytes();
        for p in ["story/slides/slide.xml", "story/slides/slide2.xml", "story/slides/slide3.xml", "story/slides/slide4.xml"] {
            let f = f.iter_mut().find(|(n, _)| n == p).unwrap();
            f.1 = String::from_utf8(f.1.clone()).unwrap().replace("</sldLayerLst>", &format!("{layers}</sldLayerLst>")).into_bytes();
        }
    })
    .unwrap();
    let blocks: usize = got.course.slides().map(|s| s.base.blocks.len() + s.base.layers.iter().map(|l| l.blocks.len()).sum::<usize>()).sum();
    assert!(blocks < 100 * 100, "{blocks} blocks");
    assert!(has_note(&got, "limit for objects copied from layouts"), "{:?}", got.notes);
    assert!(!welcome(&got.course).base.blocks.is_empty());
}

#[test]
fn plain_text_that_grows_when_escaped_is_cut_to_fit() {
    // 4,000 ampersands escape to 20,000 characters.
    let objects = format!(r#"<rect g="amp" name="Amps"><trigLst/><stateLst/><loc l="0" t="0" r="10" b="10"/><plain>{}</plain></rect>"#, "&amp;".repeat(4000));
    let got = with_files(|f| replace(f, "story/slides/slide.xml", "<shapeLst>", &format!("<shapeLst>{objects}"))).unwrap();
    assert!(got.course.check().is_ok());
}

#[test]
fn a_big_layout_is_searched_for_placeholders_once() {
    // 190,000 nodes outside the object list, and 4 slides with 50 layers built on the layout each.
    let filler = "<x/>".repeat(190_000);
    let layout = format!(r#"<layout g="lay-g" internalG="lay1"><extra>{filler}</extra><shapeLst/></layout>"#);
    let layers: String = (0..50).map(|i| format!(r#"<sldLayer g="ly{i}" name="L{i}" layoutG="lay1"><shapeLst/></sldLayer>"#)).collect();
    let started = std::time::Instant::now();
    let got = with_files(|f| {
        f.iter_mut().find(|(p, _)| p == "story/slideLayouts/slideLayout.xml").unwrap().1 = layout.into_bytes();
        for p in ["story/slides/slide.xml", "story/slides/slide2.xml", "story/slides/slide3.xml", "story/slides/slide4.xml"] {
            let f = f.iter_mut().find(|(n, _)| n == p).unwrap();
            f.1 = String::from_utf8(f.1.clone()).unwrap().replace("</sldLayerLst>", &format!("{layers}</sldLayerLst>")).into_bytes();
        }
    })
    .unwrap();
    assert!(started.elapsed().as_secs_f64() < 1.5, "took {:?}", started.elapsed());
    assert!(got.course.check().is_ok());
}

#[test]
fn a_crop_just_past_the_pictures_far_edge_keeps_the_import() {
    // The rectangle starts a pixel past the right edge of a 2048 by 1366 picture.
    let got = with_big_picture(&pic(
        "Edge",
        [0.0, 0.0, 100.0, 100.0],
        r#"<crop scaleX="1" scaleY="1"><rect l="2049" t="0" r="2049.5" b="500"/></crop>"#,
    ));
    let BlockKind::Image { crop, .. } = &block(slide(&got.course, "Second"), "Edge").kind else {
        panic!("not an image")
    };
    assert!(crop.is_none(), "{crop:?}");
    assert!(got.course.check().is_ok());
}

#[test]
fn media_matching_stays_fast_with_many_items_and_files() {
    // 3,000 files and 6,000 library items whose sizes match none of them.
    let items: String = (0..6000)
        .map(|i| {
            format!(
                r#"<media g="x{i}" type="Png" displayName="x{i}.png" bytes="{}"/>"#,
                100_000 + i
            )
        })
        .collect();
    let started = std::time::Instant::now();
    let got = with_files(|f| {
        replace(
            f,
            "story/story.xml",
            r#"<media g="m-lost" type="Png" displayName="lost.png" bytes="99999"/>"#,
            &items,
        );
        for i in 0..3000 {
            f.push((format!("story/media/Rf{i}f.png"), vec![b'x'; 1 + i % 50]));
        }
    })
    .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(got.course.check().is_ok());
}

#[test]
fn two_library_items_of_one_size_take_two_different_files() {
    let (a, b) = (png(10, 10), png(10, 10));
    assert_eq!(a.len(), b.len());
    let got = with_files(|f| {
        replace(
            f,
            "story/story.xml",
            r#"<media g="m-lost" type="Png" displayName="lost.png" bytes="99999"/>"#,
            &format!(r#"<media g="t1" type="Png" displayName="t1.png" bytes="{n}"/><media g="t2" type="Png" displayName="t2.png" bytes="{n}"/>"#, n = a.len()),
        );
        f.push(("story/media/Rt1t1t1.png".into(), a));
        f.push(("story/media/Rt2t2t2.png".into(), b));
        replace(
            f,
            "story/slides/slide2.xml",
            "</shapeLst>",
            r#"<pic g="q1" name="Q1" assetG="t1"><loc l="0" t="0" r="5" b="5"/></pic><pic g="q2" name="Q2" assetG="t2"><loc l="0" t="0" r="5" b="5"/></pic></shapeLst>"#,
        );
    })
    .unwrap();
    let src = |n: &str| match &block(slide(&got.course, "Second"), n).kind {
        BlockKind::Image { src, .. } => src.as_str().to_owned(),
        _ => panic!("not an image"),
    };
    assert_ne!(src("Q1"), src("Q2"));
}
