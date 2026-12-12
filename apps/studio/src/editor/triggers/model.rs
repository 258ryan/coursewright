//! Working with a slide's trigger list: grouping it for the pane, editing
//! it (add, replace, duplicate, delete, reorder), checking a trigger before
//! it is saved, and the quick-add presets. Pure functions on plain data.

use scormcraft_core::schema::{
    ComparisonOperator, Condition, ScalarValue, Slide, Trigger, TriggerAction, TriggerEvent, VariableType,
};
use scormcraft_core::{Id, Validate, Validator};

use super::kinds::{operators_for, ActionKind, EventKind, NO_AUDIO};
use super::lookup::Lookup;
use super::sentence::{kind_label, state_exists, Sentence};
use crate::i18n::{mark, tr};
use crate::trf;

/// A slide holds at most this many triggers (`SlideBase` validation).
pub const MAX_TRIGGERS: usize = 200;

// ---------------------------------------------------------------------------
// Grouping
// ---------------------------------------------------------------------------

/// Whose list a trigger shows in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// Not tied to one object.
    Slide,
    /// Fired by, or about, this object.
    Block(Id),
    /// Tied to an object that is gone.
    Missing,
}

/// The object a trigger belongs to, by its event.
pub fn owner_of(event: &TriggerEvent, l: &Lookup) -> Owner {
    let id = match event {
        TriggerEvent::Click { target_id } | TriggerEvent::Hover { target_id } => target_id,
        TriggerEvent::MediaComplete { object_id } => object_id,
        TriggerEvent::DragDrop { source_id, .. } => source_id,
        _ => return Owner::Slide,
    };
    if l.block(id).is_some() {
        Owner::Block(id.clone())
    } else {
        Owner::Missing
    }
}

/// A heading in the pane and the triggers under it, as indexes into the
/// slide's list (which is also the order they run in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub owner: Owner,
    pub title: String,
    pub items: Vec<usize>,
}

/// "Slide triggers" first (always), then each object that has triggers in
/// slide order, then triggers whose object is gone.
pub fn group_triggers(l: &Lookup) -> Vec<Group> {
    let triggers = &l.slide.base.triggers;
    let owners: Vec<Owner> = triggers.iter().map(|t| owner_of(&t.event, l)).collect();
    let of = |o: &Owner| (0..triggers.len()).filter(|&i| &owners[i] == o).collect::<Vec<_>>();

    let mut groups = vec![Group { owner: Owner::Slide, title: tr("Slide triggers").into(), items: of(&Owner::Slide) }];
    for (id, label) in l.block_labels() {
        let items = of(&Owner::Block(id.clone()));
        if !items.is_empty() {
            groups.push(Group { owner: Owner::Block(id), title: label, items });
        }
    }
    let lost = of(&Owner::Missing);
    if !lost.is_empty() {
        groups.push(Group { owner: Owner::Missing, title: tr("Deleted objects").into(), items: lost });
    }
    groups
}

// ---------------------------------------------------------------------------
// Editing the list
// ---------------------------------------------------------------------------

/// The slide with `trigger` added at the end, or replacing the one with its
/// id. Fails when the slide is full.
pub fn with_trigger(slide: &Slide, trigger: Trigger) -> Result<Slide, String> {
    let mut s = slide.clone();
    match s.base.triggers.iter().position(|t| t.id == trigger.id) {
        Some(i) => s.base.triggers[i] = trigger,
        None if s.base.triggers.len() >= MAX_TRIGGERS => {
            return Err(trf!("A slide can have at most {max} triggers.", max = MAX_TRIGGERS));
        }
        None => s.base.triggers.push(trigger),
    }
    Ok(s)
}

pub fn without_trigger(slide: &Slide, id: &Id) -> Slide {
    let mut s = slide.clone();
    s.base.triggers.retain(|t| &t.id != id);
    s
}

/// The slide with a copy of trigger `id` right after it.
pub fn with_duplicate(slide: &Slide, id: &Id) -> Result<Slide, String> {
    let Some(i) = slide.base.triggers.iter().position(|t| &t.id == id) else { return Ok(slide.clone()) };
    if slide.base.triggers.len() >= MAX_TRIGGERS {
        return Err(trf!("A slide can have at most {max} triggers.", max = MAX_TRIGGERS));
    }
    let mut s = slide.clone();
    let mut copy = s.base.triggers[i].clone();
    copy.id = Id::new();
    s.base.triggers.insert(i + 1, copy);
    Ok(s)
}

pub fn with_enabled(slide: &Slide, id: &Id, enabled: bool) -> Slide {
    let mut s = slide.clone();
    if let Some(t) = s.base.triggers.iter_mut().find(|t| &t.id == id) {
        t.enabled = enabled;
    }
    s
}

/// Move trigger `id` before the previous trigger of its group (`up`), or
/// after the next one. The player runs triggers in list order, so this
/// changes which runs first. `None` when it is already at that end.
pub fn with_moved(slide: &Slide, group: &[usize], id: &Id, up: bool) -> Option<Slide> {
    let from = slide.base.triggers.iter().position(|t| &t.id == id)?;
    let at = group.iter().position(|&i| i == from)?;
    let to = if up { *group.get(at.checked_sub(1)?)? } else { *group.get(at + 1)? };
    let mut s = slide.clone();
    let t = s.base.triggers.remove(from);
    s.base.triggers.insert(to, t);
    Some(s)
}

/// Ids of the triggers that point at something that no longer exists.
pub fn broken_triggers(l: &Lookup) -> Vec<Id> {
    l.slide.base.triggers.iter().filter(|t| !Sentence::of(t, l).missing().is_empty()).map(|t| t.id.clone()).collect()
}

/// The slide without its broken triggers.
pub fn without_broken(l: &Lookup) -> Slide {
    let broken = broken_triggers(l);
    let mut s = l.slide.clone();
    s.base.triggers.retain(|t| !broken.contains(&t.id));
    s
}

/// A trigger with a fresh id, enabled, with no conditions.
pub fn new_trigger(event: TriggerEvent, actions: Vec<TriggerAction>) -> Trigger {
    Trigger { id: Id::new(), name: None, event, conditions: vec![], state_conditions: vec![], actions, once: false, enabled: true }
}

/// A condition on the first variable, ready to edit; `None` with no variables.
pub fn starting_condition(l: &Lookup) -> Option<Condition> {
    let v = l.course.variables.first()?;
    Some(Condition { variable_id: v.id.clone(), operator: ComparisonOperator::Eq, value: v.default_value.clone(), logic_operator: None, compare_variable_id: None })
}

// ---------------------------------------------------------------------------
// Checking a trigger
// ---------------------------------------------------------------------------

/// What's wrong with `t`, in words, or nothing if it's good to save. Covers
/// the schema's own rules, references that resolve to nothing, and what the
/// player would silently ignore (a number added to a true/false variable).
pub fn check_trigger(t: &Trigger, l: &Lookup) -> Vec<String> {
    let mut out = Vec::new();
    let mut v = Validator::default();
    t.validate(&mut v);
    out.extend(v.issues().iter().map(|i| friendly_issue(&i.path, &i.message)));

    for what in Sentence::of(t, l).missing() {
        out.push(trf!("Choose the {what} this refers to.", what = kind_label(what)));
    }
    for (n, a) in t.actions.iter().enumerate() {
        out.extend(check_action(a, l).into_iter().map(|m| if t.actions.len() > 1 { trf!("Action {n}: {message}", n = n + 1, message = m) } else { m }));
    }
    out.extend(check_event(&t.event));
    for c in &t.conditions {
        out.extend(check_condition(c, l));
    }
    out.dedup();
    out
}

/// "/actions/0/url: must be …" as "Action 1 url: must be …".
fn friendly_issue(path: &str, message: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["actions", n, rest @ ..] if n.parse::<usize>().is_ok() => {
            let n: usize = n.parse().unwrap_or(0) + 1;
            trf!("Action {n} {path}: {message}", n = n, path = rest.join(" "), message = message)
        }
        [] => message.to_owned(),
        other => format!("{}: {message}", other.join(" ")),
    }
}

fn check_event(e: &TriggerEvent) -> Vec<String> {
    match e {
        TriggerEvent::DragDrop { source_id, target_id } if source_id == target_id => {
            vec![tr("An object can't be dropped on itself.").into()]
        }
        _ => vec![],
    }
}

fn check_action(a: &TriggerAction, l: &Lookup) -> Vec<String> {
    match a {
        TriggerAction::SetVariable { variable_id, value, operator } => match l.variable(variable_id) {
            Some(v) => check_set(v.kind, *operator, value),
            None => vec![],
        },
        TriggerAction::PlayAudio { src } if src.as_str() == NO_AUDIO => vec![tr("Choose the sound to play.").into()],
        TriggerAction::ShowFeedback { message, .. } if message.0.values().all(|m| m.trim().is_empty()) => {
            vec![tr("Type the message to show.").into()]
        }
        TriggerAction::SetState { target_id, state } if state_exists(l, target_id, state) == Some(false) => {
            vec![trf!("This object has no state called “{state}”.", state = state)]
        }
        _ => vec![],
    }
}

/// Whether the player would apply `op` with `value` to a variable of `kind`.
fn check_set(kind: VariableType, op: scormcraft_core::schema::SetOperator, value: &ScalarValue) -> Vec<String> {
    use scormcraft_core::schema::SetOperator::Toggle;
    if !operators_for(kind).contains(&op) {
        return vec![trf!("{op} can't be used on a {kind} variable.", op = op_name(op), kind = type_name(kind))];
    }
    if op != Toggle && scalar_type(value) != kind {
        return vec![trf!("The value must be {article} for a {kind} variable.", article = article(kind), kind = type_name(kind))];
    }
    vec![]
}

fn op_name(op: scormcraft_core::schema::SetOperator) -> &'static str {
    use scormcraft_core::schema::SetOperator::*;
    match op {
        Set => tr("Set"),
        Add => tr("Add"),
        Subtract => tr("Subtract"),
        Multiply => tr("Multiply"),
        Divide => tr("Divide"),
        Toggle => tr("Toggle"),
    }
}

fn check_condition(c: &Condition, l: &Lookup) -> Vec<String> {
    let Some(v) = l.variable(&c.variable_id) else { return vec![] };
    if scalar_type(&c.value) != v.kind {
        return vec![trf!("Compare “{name}” with {article}.", name = v.name, article = article(v.kind))];
    }
    if v.kind != VariableType::Number && !matches!(c.operator, ComparisonOperator::Eq | ComparisonOperator::Ne) {
        return vec![trf!("A {kind} variable can only be compared with = or ≠.", kind = type_name(v.kind))];
    }
    vec![]
}

pub fn scalar_type(v: &ScalarValue) -> VariableType {
    match v {
        ScalarValue::Bool(_) => VariableType::Boolean,
        ScalarValue::Number(_) => VariableType::Number,
        ScalarValue::String(_) => VariableType::String,
    }
}

pub fn type_name(k: VariableType) -> &'static str {
    match k {
        VariableType::String => tr("text"),
        VariableType::Number => tr("number"),
        VariableType::Boolean => tr("true/false"),
    }
}

fn article(k: VariableType) -> &'static str {
    match k {
        VariableType::String => tr("a text value"),
        VariableType::Number => tr("a number"),
        VariableType::Boolean => tr("true or false"),
    }
}

/// The operators a condition on a variable of this type can use.
pub fn comparisons_for(kind: VariableType) -> &'static [ComparisonOperator] {
    match kind {
        VariableType::Number => {
            &[ComparisonOperator::Eq, ComparisonOperator::Ne, ComparisonOperator::Gt, ComparisonOperator::Ge, ComparisonOperator::Lt, ComparisonOperator::Le]
        }
        _ => &[ComparisonOperator::Eq, ComparisonOperator::Ne],
    }
}

// ---------------------------------------------------------------------------
// Quick add
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    NextSlide,
    JumpToSlide,
    ShowLayer,
    SetVariable,
    SubmitResults,
}

pub const PRESETS: [Preset; 5] =
    [Preset::NextSlide, Preset::JumpToSlide, Preset::ShowLayer, Preset::SetVariable, Preset::SubmitResults];

impl Preset {
    pub fn label(self) -> &'static str {
        match self {
            Preset::NextSlide => mark("Next slide when clicked"),
            Preset::JumpToSlide => mark("Jump to slide when clicked"),
            Preset::ShowLayer => mark("Show layer when clicked"),
            Preset::SetVariable => mark("Set variable when clicked"),
            Preset::SubmitResults => mark("Submit quiz when clicked"),
        }
    }

    fn action(self) -> ActionKind {
        match self {
            Preset::NextSlide => ActionKind::NextSlide,
            Preset::JumpToSlide => ActionKind::GoToSlide,
            Preset::ShowLayer => ActionKind::ShowLayer,
            Preset::SetVariable => ActionKind::SetVariable,
            Preset::SubmitResults => ActionKind::SubmitResults,
        }
    }

    /// The trigger this preset makes, clicked on `selected` (else the first
    /// object on the slide). `Err` says what's missing for it to make sense.
    pub fn build(self, l: &Lookup, selected: Option<&Id>) -> Result<Trigger, &'static str> {
        let blocks = l.slide.all_blocks();
        let target = selected.filter(|id| l.block(id).is_some()).cloned().or_else(|| blocks.first().map(|b| b.id().clone()));
        let Some(target) = target else { return Err(tr("Add an object to the slide first.")) };
        match self {
            Preset::ShowLayer if l.slide.base.layers.is_empty() => return Err(tr("This slide has no layers yet.")),
            Preset::SetVariable if l.course.variables.is_empty() => return Err(tr("Add a variable first.")),
            _ => {}
        }
        let action = self.action().starting(l, Some(&target));
        Ok(new_trigger(TriggerEvent::Click { target_id: target }, vec![action]))
    }
}

/// What to open when the author picks "New trigger": a click on the
/// selected object that shows the next slide.
pub fn blank_trigger(l: &Lookup, selected: Option<&Id>) -> Trigger {
    let event = EventKind::Click.starting(l, selected);
    new_trigger(event, vec![ActionKind::NextSlide.starting(l, selected)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::triggers::lookup::fixture::{course, id};
    use scormcraft_core::schema::{LinkTarget, SetOperator};

    fn slide_with(triggers: Vec<Trigger>) -> (scormcraft_core::schema::Course, Slide) {
        let c = course();
        let mut s = c.find_slide(&id(3)).unwrap().clone();
        s.base.triggers = triggers;
        (c, s)
    }

    fn click(target: u32, n: u32) -> Trigger {
        let mut t = new_trigger(TriggerEvent::Click { target_id: id(target) }, vec![TriggerAction::NextSlide]);
        t.id = id(n);
        t
    }

    fn slide_start(n: u32) -> Trigger {
        let mut t = new_trigger(TriggerEvent::SlideStart, vec![TriggerAction::NextSlide]);
        t.id = id(n);
        t
    }

    #[test]
    fn groups_follow_slide_order_with_slide_triggers_first() {
        let (c, s) = slide_with(vec![click(9, 100), slide_start(101), click(4, 102), click(99, 103), click(9, 104)]);
        let g = group_triggers(&Lookup::new(&c, &s));
        let shape: Vec<_> = g.iter().map(|x| (x.title.as_str(), x.items.clone())).collect();
        assert_eq!(shape, vec![("Slide triggers", vec![1]), ("Start", vec![2]), ("Button 2", vec![0, 4]), ("Deleted objects", vec![3])]);
    }

    #[test]
    fn slide_group_is_listed_even_when_empty() {
        let (c, s) = slide_with(vec![]);
        let g = group_triggers(&Lookup::new(&c, &s));
        assert_eq!(g.len(), 1);
        assert!(g[0].items.is_empty());
    }

    #[test]
    fn moving_swaps_within_the_group_and_stops_at_the_ends() {
        let (_, s) = slide_with(vec![click(9, 100), slide_start(101), click(9, 102)]);
        let group = [0, 2];
        let up = with_moved(&s, &group, &id(102), true).unwrap();
        let order: Vec<_> = up.base.triggers.iter().map(|t| t.id.clone()).collect();
        assert_eq!(order, vec![id(102), id(100), id(101)]);
        assert!(with_moved(&s, &group, &id(100), true).is_none());
        assert!(with_moved(&s, &group, &id(102), false).is_none());
        let down = with_moved(&s, &group, &id(100), false).unwrap();
        let order: Vec<_> = down.base.triggers.iter().map(|t| t.id.clone()).collect();
        assert_eq!(order, vec![id(101), id(102), id(100)]);
    }

    #[test]
    fn add_replace_duplicate_delete() {
        let (_, s) = slide_with(vec![click(4, 100)]);
        let added = with_trigger(&s, click(9, 101)).unwrap();
        assert_eq!(added.base.triggers.len(), 2);
        let mut edited = click(9, 100);
        edited.once = true;
        let replaced = with_trigger(&added, edited).unwrap();
        assert_eq!(replaced.base.triggers.len(), 2);
        assert!(replaced.base.triggers[0].once);
        let dup = with_duplicate(&replaced, &id(100)).unwrap();
        assert_eq!(dup.base.triggers.len(), 3);
        assert_ne!(dup.base.triggers[1].id, id(100));
        assert_eq!(dup.base.triggers[1].event, dup.base.triggers[0].event);
        let gone = without_trigger(&dup, &id(100));
        assert_eq!(gone.base.triggers.len(), 2);
        assert!(!with_enabled(&gone, &gone.base.triggers[0].id.clone(), false).base.triggers[0].enabled);
    }

    #[test]
    fn broken_triggers_can_be_swept_out() {
        let (c, s) = slide_with(vec![click(4, 100), click(99, 101), slide_start(102)]);
        let l = Lookup::new(&c, &s);
        assert_eq!(broken_triggers(&l), vec![id(101)]);
        let kept: Vec<_> = without_broken(&l).base.triggers.iter().map(|t| t.id.clone()).collect();
        assert_eq!(kept, vec![id(100), id(102)]);
    }

    #[test]
    fn a_full_slide_refuses_more() {
        let many = (0..MAX_TRIGGERS as u32).map(|n| slide_start(1000 + n)).collect();
        let (_, s) = slide_with(many);
        assert!(with_trigger(&s, click(4, 5000)).is_err());
        assert!(with_duplicate(&s, &id(1000)).is_err());
        // Replacing is still fine.
        assert!(with_trigger(&s, slide_start(1000)).is_ok());
    }

    #[test]
    fn a_good_trigger_has_no_problems() {
        let (c, s) = slide_with(vec![]);
        let l = Lookup::new(&c, &s);
        assert_eq!(check_trigger(&click(4, 1), &l), Vec::<String>::new());
        assert_eq!(check_trigger(&blank_trigger(&l, None), &l), Vec::<String>::new());
    }

    #[test]
    fn problems_are_explained() {
        let (c, s) = slide_with(vec![]);
        let l = Lookup::new(&c, &s);
        let mut t = click(99, 1);
        t.actions = vec![
            TriggerAction::SetVariable { variable_id: id(51), value: ScalarValue::Number(1.0), operator: SetOperator::Add },
            TriggerAction::SetVariable { variable_id: id(50), value: ScalarValue::String("x".into()), operator: SetOperator::Set },
            TriggerAction::OpenUrl { url: "http://nope.example".into(), target: LinkTarget::Blank },
        ];
        t.conditions = vec![Condition { variable_id: id(51), operator: ComparisonOperator::Gt, value: ScalarValue::Bool(true), logic_operator: None, compare_variable_id: None }];
        let p = check_trigger(&t, &l);
        assert!(p.contains(&"Choose the object this refers to.".to_owned()), "{p:?}");
        assert!(p.iter().any(|m| m.starts_with("Action 1: Add can't be used on a true/false")), "{p:?}");
        assert!(p.iter().any(|m| m.starts_with("Action 2: The value must be a number")), "{p:?}");
        assert!(p.iter().any(|m| m.starts_with("Action 3 url")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("can only be compared with")), "{p:?}");
    }

    #[test]
    fn an_empty_action_list_is_refused() {
        let (c, s) = slide_with(vec![]);
        let mut t = click(4, 1);
        t.actions.clear();
        let p = check_trigger(&t, &Lookup::new(&c, &s));
        assert!(p.iter().any(|m| m.contains("actions")), "{p:?}");
    }

    #[test]
    fn presets_explain_what_they_lack() {
        let (c, s) = slide_with(vec![]);
        let l = Lookup::new(&c, &s);
        let t = Preset::JumpToSlide.build(&l, Some(&id(9))).unwrap();
        assert_eq!(t.event, TriggerEvent::Click { target_id: id(9) });
        assert_eq!(t.actions, vec![TriggerAction::GoToSlide { slide_id: id(7) }]);
        assert!(Preset::ShowLayer.build(&l, None).is_ok());
        // A selection that isn't on this slide falls back to the first object.
        let t = Preset::NextSlide.build(&l, Some(&id(99))).unwrap();
        assert_eq!(t.event, TriggerEvent::Click { target_id: id(4) });

        let mut bare = s.clone();
        bare.base.layers.clear();
        assert_eq!(Preset::ShowLayer.build(&Lookup::new(&c, &bare), None), Err("This slide has no layers yet."));
        bare.base.blocks.clear();
        assert_eq!(Preset::NextSlide.build(&Lookup::new(&c, &bare), None), Err("Add an object to the slide first."));
    }

    #[test]
    fn every_preset_makes_a_valid_trigger() {
        let (c, s) = slide_with(vec![]);
        let l = Lookup::new(&c, &s);
        for p in PRESETS {
            let t = p.build(&l, None).unwrap();
            assert_eq!(check_trigger(&t, &l), Vec::<String>::new(), "{p:?}");
        }
    }

    #[test]
    fn audio_placeholder_and_empty_message_are_refused() {
        let (c, s) = slide_with(vec![]);
        let l = Lookup::new(&c, &s);
        for kind in [ActionKind::PlayAudio, ActionKind::ShowFeedback] {
            let mut t = click(4, 1);
            t.actions = vec![kind.starting(&l, None)];
            assert!(!check_trigger(&t, &l).is_empty(), "{kind:?}");
        }
    }
}
