//! PowerPoint's "on click of" animations: clicking one object shows or hides
//! others. Each animated object moves to a layer of its own, and click
//! triggers on the clicked object show or hide those layers, one step per
//! click. A sequence of several steps counts its clicks in a slide variable.
//!
//! Entrance effects play when the layer is shown; exit effects hide it at
//! once. Objects on a layer draw above the rest of the slide.

use std::collections::{HashMap, HashSet};

use scormcraft_core::schema::{
    AnimationType, Block, ComparisonOperator, Condition, ScalarValue, SetOperator, SlideLayer, TimelineEntry, Trigger, TriggerAction, TriggerEvent, Variable, VariableScope, VariableType,
};
use scormcraft_core::Id;
use serde_json::json;

use crate::timing::{Animations, Effect};

/// The schema's most layers on a slide.
const MAX_LAYERS: usize = 50;
const MAX_STEPS: usize = 20;

#[derive(Default)]
pub struct Built {
    pub layers: Vec<SlideLayer>,
    pub triggers: Vec<Trigger>,
    pub variables: Vec<Variable>,
    /// What could not be carried over, for the import notes.
    pub skipped: Vec<&'static str>,
}

fn hides(a: AnimationType) -> bool {
    matches!(a, AnimationType::FadeOut | AnimationType::ZoomOut)
}

/// Move the objects the sequences animate out of `blocks` onto layers, and
/// make the triggers that drive them.
pub fn build(anim: &Animations, shape_ids: &HashMap<u32, Vec<Id>>, blocks: &mut Vec<Block>) -> Built {
    let mut built = Built::default();
    // An object animated by the slide's own order stays where it is.
    let in_order: HashSet<u32> = anim.effects.iter().map(|e| e.spid).collect();
    let mut layer_of: HashMap<u32, Id> = HashMap::new();
    for (n, seq) in anim.sequences.iter().enumerate() {
        let Some(clicked) = shape_ids.get(&seq.trigger) else {
            built.skipped.push("a click animation whose clicked object was not imported was left out.");
            continue;
        };
        let mut steps: Vec<Vec<TriggerAction>> = Vec::new();
        for effects in seq.steps.iter().take(MAX_STEPS) {
            let mut actions: Vec<TriggerAction> = Vec::new();
            for effect in effects {
                let Some(layer) = layer_for(effect, effects, shape_ids, &in_order, blocks, &mut layer_of, &mut built) else { continue };
                let action = if hides(effect.animation) { TriggerAction::HideLayer { layer_id: layer } } else { TriggerAction::ShowLayer { layer_id: layer } };
                if !actions.contains(&action) && actions.len() < 49 {
                    actions.push(action);
                }
            }
            if !actions.is_empty() {
                steps.push(actions);
            }
        }
        if steps.is_empty() {
            continue;
        }
        let counter = (steps.len() > 1).then(|| Id::with_prefix("var"));
        if let Some(id) = &counter {
            built.variables.push(Variable {
                id: id.clone(),
                name: format!("Clicks {} {}", n + 1, &id.to_string()[id.to_string().len() - 8..]),
                kind: VariableType::Number,
                default_value: ScalarValue::Number(0.0),
                scope: VariableScope::Slide,
                system: false,
            });
        }
        // Later steps come first: a step that counts up must not let the next
        // one fire on the same click.
        for block in clicked {
            for (step, actions) in steps.iter().enumerate().rev() {
                let mut actions = actions.clone();
                let mut conditions = Vec::new();
                if let Some(id) = &counter {
                    conditions.push(Condition { variable_id: id.clone(), operator: ComparisonOperator::Eq, value: ScalarValue::Number(step as f64), logic_operator: None, compare_variable_id: None });
                    actions.push(TriggerAction::SetVariable { variable_id: id.clone(), value: ScalarValue::Number(1.0), operator: SetOperator::Add });
                }
                built.triggers.push(Trigger {
                    id: Id::with_prefix("trigger"),
                    name: None,
                    event: TriggerEvent::Click { target_id: block.clone() },
                    conditions,
                    state_conditions: Vec::new(),
                    actions,
                    once: false,
                    enabled: true,
                });
            }
        }
    }
    built
}

/// The layer holding an effect's object, made on first use.
fn layer_for(
    effect: &Effect,
    step: &[Effect],
    shape_ids: &HashMap<u32, Vec<Id>>,
    in_order: &HashSet<u32>,
    blocks: &mut Vec<Block>,
    layer_of: &mut HashMap<u32, Id>,
    built: &mut Built,
) -> Option<Id> {
    if let Some(id) = layer_of.get(&effect.spid) {
        return Some(id.clone());
    }
    if in_order.contains(&effect.spid) {
        built.skipped.push("an object animated both by clicks and by the slide's own order kept only the latter.");
        return None;
    }
    let ids = shape_ids.get(&effect.spid)?;
    if !ids.iter().all(|id| blocks.iter().any(|b| &b.base.id == id)) {
        built.skipped.push("a click animation on an object inside a group was left out.");
        return None;
    }
    if built.layers.len() == MAX_LAYERS {
        built.skipped.push("only the first click animations were imported.");
        return None;
    }
    let (moved, kept): (Vec<Block>, Vec<Block>) = std::mem::take(blocks).into_iter().partition(|b| ids.contains(&b.base.id));
    *blocks = kept;
    // Shown from the start when the first thing a click does is take it away.
    let visible = hides(effect.animation);
    let entries: Vec<TimelineEntry> = if visible {
        Vec::new()
    } else {
        let start = step.iter().map(|e| e.start_ms).fold(f64::INFINITY, f64::min);
        ids.iter().map(|id| TimelineEntry::new(id.clone(), effect.animation, effect.start_ms - start, effect.duration_ms)).collect()
    };
    let length = entries.iter().map(|e| e.start_time + e.duration).fold(0.0, f64::max);
    let id = Id::with_prefix("layer");
    let name = moved.first().and_then(|b| b.base.name.clone()).unwrap_or_else(|| "Click animation".into());
    let mut layer = json!({ "id": id, "name": name, "blocks": moved, "visible": visible });
    if !entries.is_empty() {
        layer["timeline"] = json!({ "duration": length, "entries": entries });
    }
    match serde_json::from_value(layer) {
        Ok(layer) => built.layers.push(layer),
        Err(_) => return None,
    }
    layer_of.insert(effect.spid, id.clone());
    Some(id)
}
