//! Which block is drawn on top. On a slide or layer that is each block's
//! `layerOrder` (imports set it), then list order between equals, so moving a
//! block has to change both. Inside a container, list order alone is the
//! layout.

use scormcraft_core::schema::{Block, BlockKind, Course};
use scormcraft_core::Id;
use scormcraft_edit::{find_block, locate, Op, Parent};

fn list<'a>(course: &'a Course, parent: &Parent) -> Option<&'a [Block]> {
    match parent {
        Parent::Slide(id) => course.find_slide(id).map(|s| s.base.blocks.as_slice()),
        Parent::Layer(id) => course.slides().flat_map(|s| &s.base.layers).find(|l| &l.id == id).map(|l| l.blocks.as_slice()),
        Parent::Block(id) => match &find_block(course, id)?.kind {
            BlockKind::Group { children } | BlockKind::Container { children, .. } => Some(children),
            BlockKind::ScrollPanel { inner_blocks, .. } => Some(inner_blocks),
            _ => None,
        },
    }
}

fn is_layout(course: &Course, parent: &Parent) -> bool {
    matches!(parent, Parent::Block(id) if matches!(find_block(course, id).map(|b| &b.kind), Some(BlockKind::Container { .. })))
}

/// `blocks` back to front, as they are drawn.
pub fn painted<'a>(course: &Course, parent: &Parent, blocks: &'a [Block]) -> Vec<&'a Block> {
    let mut out: Vec<&Block> = blocks.iter().collect();
    if !is_layout(course, parent) {
        out.sort_by_key(|b| b.base.layer_order);
    }
    out
}

/// Where `id` sits back to front among its siblings: its parent, its place,
/// and how many there are.
pub fn place(course: &Course, id: &Id) -> Option<(Parent, usize, usize)> {
    let (parent, _) = locate(course, id)?;
    let siblings = painted(course, &parent, list(course, &parent)?);
    let at = siblings.iter().position(|b| b.id() == id)?;
    let count = siblings.len();
    Some((parent, at, count))
}

/// The `layerOrder` that draws a new block in front of everything in `parent`.
pub fn front(course: &Course, parent: &Parent) -> u32 {
    if is_layout(course, parent) {
        return 0;
    }
    list(course, parent).and_then(|l| l.iter().map(|b| b.base.layer_order).max()).map_or(0, |n| n.saturating_add(1))
}

/// Move `id` to place `to`, counted from the back. `None` when nothing moves.
pub fn restack(course: &Course, id: &Id, to: usize) -> Option<Op> {
    let (parent, at, count) = place(course, id)?;
    let to = to.min(count.checked_sub(1)?);
    if to == at {
        return None;
    }
    let mut order: Vec<Block> = painted(course, &parent, list(course, &parent)?).into_iter().cloned().collect();
    let moving = order.remove(at);
    order.insert(to, moving);
    let layout = is_layout(course, &parent);
    let mut ops = Vec::new();
    for (index, mut block) in order.into_iter().enumerate() {
        ops.push(Op::MoveBlock { id: block.id().clone(), parent: parent.clone(), index });
        let n = index as u32 + 1;
        if !layout && block.base.layer_order != n {
            block.base.layer_order = n;
            ops.push(Op::ReplaceBlock { block });
        }
    }
    Some(Op::Batch { ops })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scormcraft_core::schema::{Position, Size};
    use scormcraft_edit::apply;

    fn block(order: u32) -> Block {
        let kind = BlockKind::Embed { html: String::new() };
        let mut b = Block::new(Position { x: 0.0, y: 0.0 }, Size { width: 10.0, height: 10.0 }, kind);
        b.base.layer_order = order;
        b
    }

    fn drawn(course: &Course, parent: &Parent) -> Vec<Id> {
        painted(course, parent, list(course, parent).unwrap()).iter().map(|b| b.id().clone()).collect()
    }

    #[test]
    fn imported_blocks_restack_and_new_ones_land_in_front() {
        let mut course = crate::library::blank_course("T", "en");
        // Listed in one order, drawn in another.
        let (a, b, c) = (block(3), block(1), block(2));
        let ids = [a.id().clone(), b.id().clone(), c.id().clone()];
        course.scenes[0].slides[0].base.blocks = vec![a, b, c];
        let parent = locate(&course, &ids[0]).unwrap().0;
        assert_eq!(drawn(&course, &parent), [ids[1].clone(), ids[2].clone(), ids[0].clone()]);
        assert_eq!(front(&course, &parent), 4);

        let before = course.clone();
        let op = restack(&course, &ids[1], 2).unwrap();
        let undo = apply(&mut course, op).unwrap();
        assert_eq!(drawn(&course, &parent), [ids[2].clone(), ids[0].clone(), ids[1].clone()]);
        assert!(restack(&course, &ids[1], 2).is_none(), "already in front");
        apply(&mut course, undo).unwrap();
        assert_eq!(course, before);
    }
}
