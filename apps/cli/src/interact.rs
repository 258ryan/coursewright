//! Interactivity as MCP tools: variables, triggers, slide layers and object
//! states. Each builds the real schema type (so a mistake is caught with the
//! field's name), gives it a fresh id, and saves through the same path as
//! every other change: the whole course must validate, and an assistant
//! can't add self-loading web addresses or embed HTML.

use scormcraft_core::schema::{Course, ObjectState, Slide, SlideLayer, Trigger, TriggerAction, TriggerEvent, Variable};
use scormcraft_core::Id;
use scormcraft_edit::Op;
use serde_json::{json, Value};

use crate::authoring::{commit, opt, s, tool};
use crate::target::Target;

pub fn tools() -> Vec<Value> {
    let path = json!({ "type": "string", "description": "A course folder, a course .json file, or app:<course id>." });
    let slide = json!({ "type": "string", "description": "The slide's id (see course_inspect)." });
    vec![
        tool(
            "variable_add",
            "Add a course variable (for scores, choices, progress) that triggers can set and test. Returns its id.",
            json!({
                "path": path,
                "name": { "type": "string" },
                "type": { "type": "string", "enum": ["string", "number", "boolean"] },
                "value": { "description": "The starting value, of the variable's type. Default: \"\", 0 or false." },
                "scope": { "type": "string", "enum": ["course", "slide"], "description": "Default course." }
            }),
            &["path", "name", "type"],
        ),
        tool("variable_list", "The course's variables, with their ids, types and starting values.", json!({ "path": path }), &["path"]),
        tool(
            "trigger_add",
            concat!(
                "Make a slide react: when an event happens (and any conditions hold), run actions. Returns the trigger's id.\n",
                "event (one of): {\"type\":\"click\",\"targetId\":\"<block id>\"}, {\"type\":\"hover\",\"targetId\"}, {\"type\":\"slideStart\"}, {\"type\":\"slideEnd\"}, ",
                "{\"type\":\"timelineEnd\"}, {\"type\":\"timelineReach\",\"time\":3000}, {\"type\":\"variableChange\",\"variableId\"}, {\"type\":\"mediaComplete\",\"objectId\"}, ",
                "{\"type\":\"keyPress\",\"key\":\"Enter\"}, {\"type\":\"quizPass\"}, {\"type\":\"quizFail\"}.\n",
                "actions (one or more): {\"type\":\"goToSlide\",\"slideId\"}, {\"type\":\"nextSlide\"}, {\"type\":\"prevSlide\"}, {\"type\":\"showLayer\",\"layerId\"}, ",
                "{\"type\":\"hideLayer\",\"layerId\"}, {\"type\":\"toggleLayer\",\"layerId\"}, {\"type\":\"setVariable\",\"variableId\",\"value\",\"operator\":\"set|add|subtract|multiply|toggle\"}, ",
                "{\"type\":\"setState\",\"targetId\",\"state\"}, {\"type\":\"playMedia\",\"objectId\"}, {\"type\":\"pauseMedia\",\"objectId\"}, {\"type\":\"stopMedia\",\"objectId\"}, {\"type\":\"showFeedback\",\"message\":{\"en\":\"…\"},\"style\":\"success|error|info\"}, ",
                "{\"type\":\"submitResults\"}, {\"type\":\"lockNavigation\"}, {\"type\":\"unlockNavigation\"}, {\"type\":\"exitCourse\"}.\n",
                "conditions (optional, all must hold unless logicOperator says or): {\"variableId\",\"operator\":\"==|!=|>|<|>=|<=\",\"value\"}."
            ),
            json!({
                "path": path,
                "slide": slide,
                "event": { "type": "object" },
                "actions": { "type": "array", "minItems": 1, "maxItems": 50, "items": { "type": "object" } },
                "conditions": { "type": "array", "maxItems": 20, "items": { "type": "object" } },
                "name": { "type": "string" },
                "once": { "type": "boolean", "description": "Run only the first time. Default false." }
            }),
            &["path", "slide", "event", "actions"],
        ),
        tool("trigger_list", "A slide's triggers (or every slide's), with their ids, events and actions.", json!({ "path": path, "slide": slide }), &["path"]),
        tool(
            "trigger_remove",
            "Remove a trigger from a slide.",
            json!({ "path": path, "slide": slide, "trigger": { "type": "string", "description": "The trigger's id." } }),
            &["path", "slide", "trigger"],
        ),
        tool(
            "layer_add",
            "Add a layer to a slide: content shown over the slide when a trigger shows it (feedback, a pop-up, a detail). Returns its id; put blocks on it with course_edit insertBlock and parent {\"kind\":\"layer\",\"id\":\"<layer id>\"}, then show it with trigger_add's showLayer.",
            json!({
                "path": path,
                "slide": slide,
                "name": { "type": "string" },
                "dialog": { "type": "boolean", "description": "Show it as a dialog the learner closes. Default false." },
                "hideBaseObjects": { "type": "boolean", "description": "Hide the slide's own objects while it shows. Default false." },
                "pauseBaseTimeline": { "type": "boolean", "description": "Pause the slide's timeline while it shows. Default false." }
            }),
            &["path", "slide", "name"],
        ),
        tool(
            "state_add",
            "Give an object a named state (e.g. \"Selected\", \"Visited\", or a custom one) with the properties that change in it, such as {\"fill\":\"#1f6b5c\",\"opacity\":0.5}. A trigger's setState switches to it; Hover, Down and Disabled are used by the player automatically.",
            json!({
                "path": path,
                "block": { "type": "string", "description": "The object's id." },
                "name": { "type": "string" },
                "overrides": { "type": "object", "description": "The object's properties in this state (fill, background, opacity, border, style, …), as in its JSON." }
            }),
            &["path", "block", "name"],
        ),
    ]
}

pub fn call(name: &str, args: &Value) -> Option<Result<String, String>> {
    Some(match name {
        "variable_add" => variable_add(args),
        "variable_list" => variable_list(args),
        "trigger_add" => trigger_add(args),
        "trigger_list" => trigger_list(args),
        "trigger_remove" => trigger_remove(args),
        "layer_add" => layer_add(args),
        "state_add" => state_add(args),
        _ => return None,
    })
}

fn slide_of<'a>(c: &'a Course, id: &str) -> Result<&'a Slide, String> {
    c.slides().find(|x| x.id().as_str() == id).ok_or_else(|| format!("the course has no slide {id}"))
}

fn variable_add(args: &Value) -> Result<String, String> {
    let f = Target::at(s(args, "path")?)?;
    let c = f.load()?;
    let kind = s(args, "type")?;
    let value = match (kind, args.get("value")) {
        (_, Some(v)) if !v.is_null() => v.clone(),
        ("number", _) => json!(0),
        ("boolean", _) => json!(false),
        _ => json!(""),
    };
    let id = Id::new();
    let v: Variable = serde_json::from_value(json!({
        "id": id.to_string(), "name": s(args, "name")?, "type": kind, "defaultValue": value, "scope": opt(args, "scope").unwrap_or("course")
    }))
    .map_err(|e| format!("not a valid variable: {e}"))?;
    if c.variables.iter().any(|x| x.name == v.name) {
        return Err(format!("the course already has a variable named {:?}", v.name));
    }
    let mut variables = c.variables.clone();
    variables.push(v);
    commit(&f, c, Op::SetVariables { variables }, format!("Added variable {:?}: {id}", s(args, "name")?))
}

fn variable_list(args: &Value) -> Result<String, String> {
    let c = Target::at(s(args, "path")?)?.load()?;
    if c.variables.is_empty() {
        return Ok("The course has no variables.".into());
    }
    Ok(c.variables
        .iter()
        .map(|v| format!("{}  {:?}  {}  starts at {}", v.id, v.name, serde_json::to_value(v.kind).unwrap_or_default(), serde_json::to_string(&v.default_value).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn trigger_add(args: &Value) -> Result<String, String> {
    let f = Target::at(s(args, "path")?)?;
    let c = f.load()?;
    let mut slide = slide_of(&c, s(args, "slide")?)?.clone();
    let id = Id::new();
    let mut t = json!({
        "id": id.to_string(),
        "event": args.get("event").cloned().unwrap_or(Value::Null),
        "actions": args.get("actions").cloned().unwrap_or(Value::Null),
        "conditions": args.get("conditions").cloned().unwrap_or_else(|| json!([])),
        "once": args.get("once").and_then(Value::as_bool).unwrap_or(false),
    });
    if let Some(n) = opt(args, "name") {
        t["name"] = json!(n);
    }
    let trigger: Trigger = serde_path_to_error::deserialize(t).map_err(|e| format!("not a valid trigger at {}: {}. See this tool's description for the shapes.", e.path(), e.inner()))?;
    let said = format!("Added trigger {id} to slide \"{}\": {}.", slide.base.name, sentence(&trigger));
    slide.base.triggers.push(trigger);
    commit(&f, c, Op::ReplaceSlide { slide }, said)
}

/// A trigger in a few words, for listings.
fn sentence(t: &Trigger) -> String {
    let tag = |v: Value| v.get("type").and_then(Value::as_str).unwrap_or("?").to_owned();
    let event = match &t.event {
        TriggerEvent::Click { target_id } => format!("click on {target_id}"),
        other => tag(serde_json::to_value(other).unwrap_or_default()),
    };
    let actions: Vec<String> = t
        .actions
        .iter()
        .map(|a| match a {
            TriggerAction::GoToSlide { slide_id } => format!("go to slide {slide_id}"),
            TriggerAction::ShowLayer { layer_id } => format!("show layer {layer_id}"),
            TriggerAction::SetVariable { variable_id, value, .. } => format!("set {variable_id} to {}", serde_json::to_string(value).unwrap_or_default()),
            other => tag(serde_json::to_value(other).unwrap_or_default()),
        })
        .collect();
    let when = if t.conditions.is_empty() { String::new() } else { format!(" if {} condition(s) hold", t.conditions.len()) };
    format!("on {event}{when}: {}", actions.join(", "))
}

fn trigger_list(args: &Value) -> Result<String, String> {
    let c = Target::at(s(args, "path")?)?.load()?;
    let only = opt(args, "slide");
    let mut out = Vec::new();
    for slide in c.slides().filter(|x| only.is_none_or(|id| x.id().as_str() == id)) {
        for t in &slide.base.triggers {
            out.push(format!("{}  slide \"{}\"  {}", t.id, slide.base.name, sentence(t)));
        }
    }
    Ok(if out.is_empty() { "No triggers.".into() } else { out.join("\n") })
}

fn trigger_remove(args: &Value) -> Result<String, String> {
    let f = Target::at(s(args, "path")?)?;
    let c = f.load()?;
    let mut slide = slide_of(&c, s(args, "slide")?)?.clone();
    let id = s(args, "trigger")?;
    let before = slide.base.triggers.len();
    slide.base.triggers.retain(|t| t.id.as_str() != id);
    if slide.base.triggers.len() == before {
        return Err(format!("slide \"{}\" has no trigger {id}", slide.base.name));
    }
    let said = format!("Removed trigger {id} from slide \"{}\".", slide.base.name);
    commit(&f, c, Op::ReplaceSlide { slide }, said)
}

fn layer_add(args: &Value) -> Result<String, String> {
    let f = Target::at(s(args, "path")?)?;
    let c = f.load()?;
    let mut slide = slide_of(&c, s(args, "slide")?)?.clone();
    let id = Id::new();
    let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
    let layer: SlideLayer = serde_json::from_value(json!({
        "id": id.to_string(), "name": s(args, "name")?, "isDialog": flag("dialog"),
        "hideBaseObjects": flag("hideBaseObjects"), "pauseBaseTimeline": flag("pauseBaseTimeline")
    }))
    .map_err(|e| format!("not a valid layer: {e}"))?;
    slide.base.layers.push(layer);
    let said = format!("Added layer {:?} to slide \"{}\": {id}", s(args, "name")?, slide.base.name);
    commit(&f, c, Op::ReplaceSlide { slide }, said)
}

fn state_add(args: &Value) -> Result<String, String> {
    let f = Target::at(s(args, "path")?)?;
    let c = f.load()?;
    let block_id = s(args, "block")?;
    let id = Id::try_from(block_id).map_err(|e| format!("{block_id:?} isn't an id: {e}"))?;
    let mut block = scormcraft_edit::find_block(&c, &id).cloned().ok_or_else(|| format!("the course has no object {block_id}"))?;
    let name = s(args, "name")?;
    let mut state = json!({ "name": name });
    if let Some(o) = args.get("overrides").filter(|o| o.is_object()) {
        state["overrides"] = o.clone();
    }
    let state: ObjectState = serde_json::from_value(state).map_err(|e| format!("not a valid state: {e}"))?;
    block.base.states.retain(|x| x.name != name);
    block.base.states.push(state);
    commit(&f, c, Op::ReplaceBlock { block }, format!("Object {block_id} has a state {name:?}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{self, Folder};

    fn course() -> (String, Course) {
        let d = std::env::temp_dir().join(format!("scormcraft-interact-{}-{}", std::process::id(), Id::new()));
        let p = d.join("c").to_string_lossy().into_owned();
        folder::create(&Folder::at(&p), "T", "en", false).unwrap();
        crate::authoring::call("slide_add", &json!({ "path": p, "title": "Pick one", "buttons": ["Go"] })).unwrap().unwrap();
        let c = Folder::at(&p).load().unwrap();
        (p, c)
    }

    fn ok(name: &str, args: Value) -> String {
        call(name, &args).expect("a tool").unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn id_in(text: &str) -> String {
        text.split(|c: char| c.is_whitespace() || c == ':' || c == '"').find(|w| Id::try_from(*w).is_ok() && w.len() >= 36).unwrap().to_owned()
    }

    #[test]
    fn a_button_that_sets_a_variable_and_shows_a_layer() {
        let (p, c) = course();
        let slide = c.scenes[0].slides[1].clone();
        let button = slide.all_blocks().into_iter().find(|b| serde_json::to_value(b).unwrap()["type"] == "button").unwrap().base.id.to_string();
        let var = id_in(&ok("variable_add", json!({ "path": p, "name": "Choice", "type": "string" })));
        let layer = id_in(&ok("layer_add", json!({ "path": p, "slide": slide.id().to_string(), "name": "Feedback", "dialog": true })));
        let said = ok("trigger_add", json!({ "path": p, "slide": slide.id().to_string(), "event": { "type": "click", "targetId": button },
            "actions": [{ "type": "setVariable", "variableId": var, "value": "go" }, { "type": "showLayer", "layerId": layer }] }));
        assert!(said.contains("show layer"), "{said}");
        ok("state_add", json!({ "path": p, "block": button, "name": "Selected", "overrides": { "opacity": 0.6 } }));
        let list = ok("trigger_list", json!({ "path": p }));
        assert!(list.contains("click on") && list.contains("set "), "{list}");
        let after = Folder::at(&p).load().unwrap();
        let s = after.find_slide(slide.id()).unwrap();
        assert_eq!((s.base.triggers.len(), s.base.layers.len(), after.variables.len()), (1, 1, 1));
        assert!(ok("variable_list", json!({ "path": p })).contains("Choice"));

        let t = s.base.triggers[0].id.to_string();
        ok("trigger_remove", json!({ "path": p, "slide": slide.id().to_string(), "trigger": t }));
        assert!(Folder::at(&p).load().unwrap().find_slide(slide.id()).unwrap().base.triggers.is_empty());
    }

    #[test]
    fn mistakes_name_the_field_and_save_nothing() {
        let (p, c) = course();
        let slide = c.scenes[0].slides[1].id().to_string();
        let before = std::fs::read_to_string(Folder::at(&p).file).unwrap();
        let err = call("trigger_add", &json!({ "path": p, "slide": slide, "event": { "type": "teleport" }, "actions": [{ "type": "nextSlide" }] })).unwrap().unwrap_err();
        assert!(err.contains("event"), "{err}");
        let err = call("trigger_add", &json!({ "path": p, "slide": slide, "event": { "type": "slideStart" }, "actions": [] })).unwrap().unwrap_err();
        assert!(err.contains("actions"), "{err}");
        // A layer that doesn't exist fails the course check.
        let err = call("trigger_add", &json!({ "path": p, "slide": slide, "event": { "type": "slideStart" }, "actions": [{ "type": "showLayer", "layerId": Id::new().to_string() }] })).unwrap();
        assert!(err.is_err(), "a dangling layer is refused");
        assert_eq!(std::fs::read_to_string(Folder::at(&p).file).unwrap(), before);
        assert!(call("variable_add", &json!({ "path": p, "name": "N", "type": "number", "value": "ten" })).unwrap().is_err());
    }
}
