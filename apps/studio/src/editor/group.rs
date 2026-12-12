//! Group and ungroup (⌘G, ⇧⌘G), as in PowerPoint: freely placed blocks
//! become one group that moves, animates and is triggered as one, and come
//! apart again. Every block keeps its id, so its animations and triggers
//! keep working, and each is one undo step.
//!
//! A group's children are placed relative to its top-left corner (see
//! `BlockKind::Group`), so grouping moves their positions into the group's
//! frame and ungrouping moves them back.

use scormcraft_core::schema::{Block, BlockKind, Course, Position, Size};
use scormcraft_core::Id;
use scormcraft_edit::{apply, find_block, locate, remove_blocks, Op, Parent};

use super::flow::flow_slot;

/// Run `ops` on a copy of `course`, each against the state the ones before
/// it left, and return them as one batch. `None` if any is refused.
fn batch(course: &Course, steps: impl FnOnce(&mut Course, &mut Vec<Op>) -> Option<()>) -> Option<Op> {
    let mut scratch = course.clone();
    let mut ops = Vec::new();
    steps(&mut scratch, &mut ops)?;
    Some(Op::Batch { ops })
}

/// Apply `op` to `c` and keep it, or give up.
fn step(c: &mut Course, ops: &mut Vec<Op>, op: Op) -> Option<()> {
    apply(c, op.clone()).ok()?;
    ops.push(op);
    Some(())
}

/// Group `ids`: two or more freely placed blocks with the same parent. The
/// group takes the place of the frontmost of them, and they keep their
/// stacking order inside it. Returns the op and the new group's id.
pub fn group_op(course: &Course, ids: &[Id]) -> Option<(Op, Id)> {
    if ids.len() < 2 {
        return None;
    }
    let mut placed: Vec<(usize, Block)> = Vec::new();
    let mut parent = None;
    for id in ids {
        // Rows, columns and grids place their own children.
        if flow_slot(course, id).is_some() {
            return None;
        }
        let (p, index) = locate(course, id)?;
        // A flow slide's root container must stay on the slide to reflow.
        if scormcraft_render::flow::is_reflow_root(find_block(course, id)?) {
            return None;
        }
        if parent.get_or_insert_with(|| p.clone()) != &p {
            return None;
        }
        placed.push((index, find_block(course, id)?.clone()));
    }
    let parent = parent?;
    placed.sort_by_key(|(i, _)| *i);
    let left = placed.iter().map(|(_, b)| b.base.position.x).fold(f64::INFINITY, f64::min);
    let top = placed.iter().map(|(_, b)| b.base.position.y).fold(f64::INFINITY, f64::min);
    let right = placed.iter().map(|(_, b)| b.base.position.x + b.base.size.width).fold(f64::NEG_INFINITY, f64::max);
    let bottom = placed.iter().map(|(_, b)| b.base.position.y + b.base.size.height).fold(f64::NEG_INFINITY, f64::max);
    let mut group = Block::new(Position { x: left, y: top }, Size { width: right - left, height: bottom - top }, BlockKind::Group { children: vec![] });
    group.base.name = Some("Group".into());
    // Drawn where the frontmost of them was.
    group.base.layer_order = placed.iter().map(|(_, b)| b.base.layer_order).max().unwrap_or(0);
    let gid = group.id().clone();
    let front = placed.last().map(|(i, _)| *i)?;
    let op = batch(course, |c, ops| {
        step(c, ops, Op::InsertBlock { parent: parent.clone(), index: front + 1, block: group })?;
        for (k, (_, b)) in placed.iter().enumerate() {
            step(c, ops, Op::MoveBlock { id: b.id().clone(), parent: Parent::Block(gid.clone()), index: k })?;
            let mut inside = b.clone();
            inside.base.position = Position { x: b.base.position.x - left, y: b.base.position.y - top };
            step(c, ops, Op::ReplaceBlock { block: inside })?;
        }
        Some(())
    })?;
    Some((op, gid))
}

/// Take `id`, a group, apart: its children go back where it was, in its
/// stacking place and on the slide where they showed. Returns the op and
/// the children's ids.
pub fn ungroup_op(course: &Course, id: &Id) -> Option<(Op, Vec<Id>)> {
    let group = find_block(course, id)?.clone();
    let BlockKind::Group { children } = &group.kind else { return None };
    let (parent, index) = locate(course, id)?;
    let origin = group.base.position;
    let ids: Vec<Id> = children.iter().map(|b| b.id().clone()).collect();
    let op = batch(course, |c, ops| {
        for (k, child) in children.iter().enumerate() {
            step(c, ops, Op::MoveBlock { id: child.id().clone(), parent: parent.clone(), index: index + 1 + k })?;
            let mut out = child.clone();
            out.base.position = Position { x: origin.x + child.base.position.x, y: origin.y + child.base.position.y };
            step(c, ops, Op::ReplaceBlock { block: out })?;
        }
        // The empty group goes, with anything that pointed at it.
        let remove = remove_blocks(c, std::slice::from_ref(id));
        step(c, ops, remove)
    })?;
    Some((op, ids))
}

/// The selected group, if exactly one group is selected.
pub fn selected_group(course: &Course, selection: &[Id]) -> Option<Id> {
    let [id] = selection else { return None };
    matches!(find_block(course, id)?.kind, BlockKind::Group { .. }).then(|| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::schema::ShapeKind;
    use scormcraft_core::Validate;

    fn shape(x: f64, y: f64) -> Block {
        Block::new(Position { x, y }, Size { width: 100.0, height: 50.0 }, crate::editor::actions::new_shape(ShapeKind::Rectangle))
    }

    fn course_with(blocks: Vec<Block>) -> Course {
        let mut c = crate::library::blank_course("T", "en");
        c.scenes[0].slides[0].base.blocks = blocks;
        c
    }

    #[test]
    fn grouping_and_ungrouping_round_trips() {
        let (a, b, c) = (shape(100.0, 100.0), shape(300.0, 200.0), shape(600.0, 400.0));
        let ids = [a.id().clone(), c.id().clone()];
        let original = course_with(vec![a.clone(), b.clone(), c.clone()]);
        let mut course = original.clone();

        let (op, gid) = group_op(&course, &ids).expect("groups");
        apply(&mut course, op).unwrap();
        assert!(course.check().is_ok(), "{:?}", course.check().err());
        let blocks = &course.scenes[0].slides[0].base.blocks;
        // b stays where it was; the group takes c's place at the front.
        assert_eq!(blocks.iter().map(|x| x.id().clone()).collect::<Vec<_>>(), [b.id().clone(), gid.clone()]);
        let group = find_block(&course, &gid).unwrap();
        assert_eq!((group.base.position.x, group.base.position.y), (100.0, 100.0));
        assert_eq!((group.base.size.width, group.base.size.height), (600.0, 350.0));
        let BlockKind::Group { children } = &group.kind else { panic!() };
        assert_eq!(children.iter().map(|x| (x.base.position.x, x.base.position.y)).collect::<Vec<_>>(), [(0.0, 0.0), (500.0, 300.0)]);

        let (op, back) = ungroup_op(&course, &gid).expect("ungroups");
        assert_eq!(back, ids);
        apply(&mut course, op).unwrap();
        let blocks = &course.scenes[0].slides[0].base.blocks;
        assert_eq!(blocks.len(), 3);
        let c_back = find_block(&course, c.id()).unwrap();
        assert_eq!((c_back.base.position.x, c_back.base.position.y), (600.0, 400.0));
        assert!(course.check().is_ok());
    }

    #[test]
    fn grouping_needs_two_blocks_with_one_parent() {
        let a = shape(0.0, 0.0);
        let course = course_with(vec![a.clone()]);
        assert!(group_op(&course, &[a.id().clone()]).is_none());
    }
}
