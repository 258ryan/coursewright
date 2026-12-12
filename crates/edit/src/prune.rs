//! Removing things without leaving dangling references.
//!
//! Blocks, layers, slides and scenes are pointed at from elsewhere:
//! triggers, timeline entries, motion paths, freeform interactions,
//! completion rules, button and hotspot actions, branching paths and
//! remediation. A course with a reference to something that no longer
//! exists fails validation, so it can't be saved or played. [`Removed`]
//! names what is going away, [`prune_course`] removes or repairs everything
//! that referred to it, and the `remove_*` functions wrap a removal and its
//! repairs into one [`Op`], so a single undo step brings it all back.

use std::collections::HashSet;

use scormcraft_core::schema::{
    Block, BlockKind, ButtonAction, ButtonActionType, Course, FreeformInteraction, HotspotAction, Scene, Slide, SlideCompletionRule, SlideKind,
    SlideLayer, TriggerAction, TriggerEvent,
};
use scormcraft_core::Id;

use crate::ops::{apply, children_mut, find_block, Op};

/// The ids of what is being removed. Removing a container removes its
/// descendants, and removing a slide removes its layers and blocks; the
/// `add_*` methods record all of them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Removed {
    pub blocks: HashSet<Id>,
    pub layers: HashSet<Id>,
    pub slides: HashSet<Id>,
    pub scenes: HashSet<Id>,
    pub cue_points: HashSet<Id>,
    pub paths: HashSet<Id>,
}

impl Removed {
    /// A block and everything inside it.
    pub fn add_block(&mut self, block: &Block) {
        block.walk(&mut |b| {
            self.blocks.insert(b.id().clone());
            self.paths.extend(b.base.motion_paths.iter().map(|m| m.id.clone()));
        });
    }

    /// A layer, its blocks and its cue points.
    pub fn add_layer(&mut self, layer: &SlideLayer) {
        self.layers.insert(layer.id.clone());
        layer.blocks.iter().for_each(|b| self.add_block(b));
        self.cue_points.extend(layer.timeline.iter().flat_map(|t| t.cue_points.iter().map(|c| c.id.clone())));
    }

    pub fn add_slide(&mut self, slide: &Slide) {
        self.slides.insert(slide.id().clone());
        slide.base.blocks.iter().for_each(|b| self.add_block(b));
        slide.base.layers.iter().for_each(|l| self.add_layer(l));
        self.cue_points.extend(slide.base.timeline.iter().flat_map(|t| t.cue_points.iter().map(|c| c.id.clone())));
    }

    pub fn add_scene(&mut self, scene: &Scene) {
        self.scenes.insert(scene.id.clone());
        scene.slides.iter().for_each(|s| self.add_slide(s));
    }

    fn names(&self, set: &HashSet<Id>, target: &str) -> bool {
        set.iter().any(|id| id.as_str() == target)
    }
}

// ---------------------------------------------------------------------------
// Repairing references
// ---------------------------------------------------------------------------

/// Repair every reference in `course` to something in `removed`: the
/// things that pointed at it are removed, or cleared where they are
/// optional. A trigger left with no actions is removed too, since a
/// trigger needs at least one.
pub fn prune_course(course: &mut Course, removed: &Removed) {
    for slide in course.scenes.iter_mut().flat_map(|s| s.slides.iter_mut()) {
        prune_slide(slide, removed);
    }
    for question in course.question_pools.iter_mut().flat_map(|p| p.questions.iter_mut()) {
        clear_remediation(&mut question.base, removed);
    }
    course.branching_paths.retain_mut(|path| {
        path.steps.retain(|s| {
            !removed.scenes.contains(&s.scene_id) && s.slide_id.as_ref().is_none_or(|id| !removed.slides.contains(id))
        });
        !path.steps.is_empty()
    });
}

/// Repair one slide's references to `removed`.
pub fn prune_slide(slide: &mut Slide, removed: &Removed) {
    if let SlideKind::Quiz { question } = &mut slide.kind {
        clear_remediation(&mut question.base, removed);
    }
    let base = &mut slide.base;
    let timelines = base.timeline.iter_mut().chain(base.layers.iter_mut().filter_map(|l| l.timeline.as_mut()));
    for timeline in timelines {
        timeline.entries.retain(|e| !removed.blocks.contains(&e.object_id));
    }
    for trigger in &mut base.triggers {
        trigger.actions.retain(|a| !action_dead(a, removed));
    }
    // A trigger that waited for a state of a removed object could never fire.
    base.triggers.retain(|t| {
        !t.actions.is_empty() && !event_dead(&t.event, removed) && !t.state_conditions.iter().any(|c| removed.blocks.contains(&c.target_id))
    });
    if base.freeform_interaction.as_mut().is_some_and(|f| !prune_freeform(f, removed)) {
        base.freeform_interaction = None;
    }
    if let Some(SlideCompletionRule::MediaComplete { object_id }) = &base.completion_rule {
        if removed.blocks.contains(object_id) {
            base.completion_rule = None;
        }
    }
    each_block_mut(&mut base.blocks, &mut |b| prune_block(b, removed));
    for layer in &mut base.layers {
        each_block_mut(&mut layer.blocks, &mut |b| prune_block(b, removed));
    }
}

fn clear_remediation(question: &mut scormcraft_core::schema::QuestionBase, removed: &Removed) {
    if question.remediation.as_ref().is_some_and(|r| removed.slides.contains(&r.slide_id)) {
        question.remediation = None;
    }
}

fn action_dead(action: &TriggerAction, r: &Removed) -> bool {
    match action {
        TriggerAction::GoToSlide { slide_id } => r.slides.contains(slide_id),
        TriggerAction::GoToScene { scene_id } => r.scenes.contains(scene_id),
        TriggerAction::ShowLayer { layer_id }
        | TriggerAction::HideLayer { layer_id }
        | TriggerAction::ToggleLayer { layer_id } => r.layers.contains(layer_id),
        TriggerAction::OpenLightbox { slide_id } => r.slides.contains(slide_id),
        TriggerAction::MoveAlongPath { path_id } => r.paths.contains(path_id),
        TriggerAction::PlayMedia { object_id } | TriggerAction::PauseMedia { object_id } | TriggerAction::StopMedia { object_id } => r.blocks.contains(object_id),
        TriggerAction::AddClass { target_id, .. } | TriggerAction::SetState { target_id, .. } => {
            r.blocks.contains(target_id)
        }
        _ => false,
    }
}

fn event_dead(event: &TriggerEvent, r: &Removed) -> bool {
    match event {
        TriggerEvent::Click { target_id } | TriggerEvent::Hover { target_id } => r.blocks.contains(target_id),
        TriggerEvent::MediaComplete { object_id } => r.blocks.contains(object_id),
        TriggerEvent::MotionComplete { path_id } => r.paths.contains(path_id),
        TriggerEvent::DragDrop { source_id, target_id } => r.blocks.contains(source_id) || r.blocks.contains(target_id),
        TriggerEvent::TimelineReach { cue_point_id, layer_id, .. } => {
            cue_point_id.as_ref().is_some_and(|id| r.cue_points.contains(id)) || layer_id.as_ref().is_some_and(|id| r.layers.contains(id))
        }
        TriggerEvent::LayerStart { layer_id } => r.layers.contains(layer_id),
        TriggerEvent::StateChange { target_id, .. } => r.blocks.contains(target_id),
        _ => false,
    }
}

/// Drop the removed blocks from an interaction. Returns false if what is
/// left can't stand as an interaction (too few choices, no input block), in
/// which case the caller removes the whole interaction.
fn prune_freeform(f: &mut FreeformInteraction, r: &Removed) -> bool {
    if !f.block_ids().into_iter().any(|id| r.blocks.contains(id)) {
        return true;
    }
    match f {
        FreeformInteraction::PickOne { choices } | FreeformInteraction::PickMany { choices } => {
            choices.retain(|c| !r.blocks.contains(&c.block_id));
            choices.len() >= 2
        }
        FreeformInteraction::TextEntry { .. } => false,
        FreeformInteraction::DragDrop { items, .. } => {
            items.retain(|i| !r.blocks.contains(&i.block_id));
            !items.is_empty()
        }
        FreeformInteraction::Hotspot { correct_block_ids } => {
            correct_block_ids.retain(|id| !r.blocks.contains(id));
            !correct_block_ids.is_empty()
        }
        FreeformInteraction::Sequence { ordered_block_ids } => {
            ordered_block_ids.retain(|id| !r.blocks.contains(id));
            ordered_block_ids.len() >= 2
        }
    }
}

/// A surviving block's own references: motion paths of removed blocks, and
/// button and hotspot actions aimed at a removed slide or layer.
fn prune_block(block: &mut Block, r: &Removed) {
    block.base.motion_paths.retain(|m| !r.blocks.contains(&m.object_id));
    match &mut block.kind {
        BlockKind::Button { action, .. } if action.as_ref().is_some_and(|a| button_dangles(a, r)) => *action = None,
        BlockKind::Hotspot { action, .. } if action.as_ref().is_some_and(|a| hotspot_dangles(a, r)) => *action = None,
        _ => {}
    }
}

fn button_dangles(action: &ButtonAction, r: &Removed) -> bool {
    action.kind == ButtonActionType::GoToSlide && action.target.as_deref().is_some_and(|t| r.names(&r.slides, t))
}

fn hotspot_dangles(action: &HotspotAction, r: &Removed) -> bool {
    action.target.as_deref().is_some_and(|t| r.names(&r.slides, t) || r.names(&r.layers, t))
}

fn each_block_mut(blocks: &mut [Block], f: &mut impl FnMut(&mut Block)) {
    for b in blocks {
        f(b);
        if let Some(children) = children_mut(b) {
            each_block_mut(children, f);
        }
    }
}

// ---------------------------------------------------------------------------
// Removal ops
// ---------------------------------------------------------------------------

/// Remove `blocks` (wherever they are) and repair everything that referred
/// to them. Ids that don't exist are skipped, and a block selected along
/// with its container goes with the container.
pub fn remove_blocks(course: &Course, blocks: &[Id]) -> Op {
    let found: Vec<&Block> = blocks.iter().filter_map(|id| find_block(course, id)).collect();
    let mut removed = Removed::default();
    let mut ops = Vec::new();
    for block in &found {
        let inside_another = found.iter().any(|other| other.id() != block.id() && contains(other, block.id()));
        if !inside_another {
            removed.add_block(block);
            ops.push(Op::RemoveBlock { id: block.id().clone() });
        }
    }
    with_repairs(course, ops, removed)
}

fn contains(container: &Block, id: &Id) -> bool {
    let mut found = false;
    container.walk(&mut |b| found |= b.id() == id);
    found
}

/// Remove a slide and repair everything that referred to it or its contents.
pub fn remove_slide(course: &Course, id: &Id) -> Op {
    let mut removed = Removed::default();
    if let Some(slide) = course.find_slide(id) {
        removed.add_slide(slide);
    }
    with_repairs(course, vec![Op::RemoveSlide { id: id.clone() }], removed)
}

/// Remove a scene with its slides and repair everything that referred to it.
pub fn remove_scene(course: &Course, id: &Id) -> Op {
    let mut removed = Removed::default();
    if let Some(scene) = course.scenes.iter().find(|s| &s.id == id) {
        removed.add_scene(scene);
    }
    with_repairs(course, vec![Op::RemoveScene { id: id.clone() }], removed)
}

/// Remove a layer of `slide` and repair everything that referred to it or
/// its blocks.
pub fn remove_layer(course: &Course, slide: &Id, layer: &Id) -> Op {
    let mut removed = Removed::default();
    let mut ops = Vec::new();
    if let Some(mut edited) = course.find_slide(slide).cloned() {
        if let Some(at) = edited.base.layers.iter().position(|l| &l.id == layer) {
            removed.add_layer(&edited.base.layers.remove(at));
            ops.push(Op::ReplaceSlide { slide: edited });
        }
    }
    with_repairs(course, ops, removed)
}

/// `primary` ops followed by the ops that repair what `removed` leaves
/// dangling. If `primary` doesn't apply, it is returned alone to fail the
/// same way when the caller applies it.
fn with_repairs(course: &Course, primary: Vec<Op>, removed: Removed) -> Op {
    let mut after = course.clone();
    if primary.iter().any(|op| apply(&mut after, op.clone()).is_err()) {
        return Op::Batch { ops: primary };
    }
    let mut repaired = after.clone();
    prune_course(&mut repaired, &removed);
    let mut ops = primary;
    ops.extend(repair_ops(&after, &repaired));
    Op::Batch { ops }
}

/// The ops that turn `before` into `repaired`, which differ only in what
/// pruning touches.
fn repair_ops(before: &Course, repaired: &Course) -> Vec<Op> {
    let mut ops: Vec<Op> = before
        .slides()
        .zip(repaired.slides())
        .filter(|(a, b)| a != b)
        .map(|(_, fixed)| Op::ReplaceSlide { slide: fixed.clone() })
        .collect();
    if before.question_pools != repaired.question_pools {
        ops.push(Op::SetQuestionPools { pools: repaired.question_pools.clone() });
    }
    if before.branching_paths != repaired.branching_paths {
        ops.push(Op::SetBranchingPaths { paths: repaired.branching_paths.clone() });
    }
    ops
}
