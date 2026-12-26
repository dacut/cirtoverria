//! Finding what is near something.

use {
    cva_kicad_scene_footprint::{overlap, union},
    cva_kicad_scene_shape::Vector,
};

type Bounds = [Vector; 2];

/// Things that each are in some rectangle, sorted so that those in the same place are found fast.
///
/// This is a binary tree: the one in the middle of a list is its root, with those left of it, or
/// above it, in the first half, and the others in the second.
#[derive(Debug)]
pub(crate) struct Boxes<T> {
    nodes: Vec<Node<T>>,
}

#[derive(Debug)]
struct Node<T> {
    bounds: Bounds,

    /// The rectangle around this and all below it in the tree.
    around: Bounds,

    value: T,
}

impl<T> Boxes<T> {
    pub(crate) fn new(boxes: Vec<(Bounds, T)>) -> Self {
        let node = |(bounds, value)| Node { bounds, around: bounds, value };
        let mut nodes: Vec<_> = boxes.into_iter().map(node).collect();
        sort(&mut nodes, 0);
        Self { nodes }
    }

    /// Whether something that may touch `bounds` is what `is_wanted` looks for.
    pub(crate) fn any(&self, bounds: Bounds, mut is_wanted: impl FnMut(&T) -> bool) -> bool {
        let mut lists = vec![&self.nodes[..]];
        while let Some(nodes) = lists.pop() {
            let (before, after) = nodes.split_at(nodes.len() / 2);
            let Some((node, after)) = after.split_first() else { continue };
            if overlap(node.around, bounds) {
                if overlap(node.bounds, bounds) && is_wanted(&node.value) {
                    return true;
                }
                lists.extend([before, after]);
            }
        }
        false
    }
}

fn sort<T>(nodes: &mut [Node<T>], axis: usize) -> Option<Bounds> {
    if nodes.is_empty() {
        return None;
    }
    let middle = |node: &Node<T>| node.bounds[0][axis] + node.bounds[1][axis];
    let (before, node, after) =
        nodes.select_nth_unstable_by(nodes.len() / 2, |a, b| middle(a).total_cmp(&middle(b)));
    for around in [sort(before, 1 - axis), sort(after, 1 - axis)].into_iter().flatten() {
        node.around = union(node.around, around);
    }
    Some(node.around)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_a_search_of_all_finds() {
        // Rectangles of different sizes all over the place.
        let rectangle = |n: u32| {
            let [x, y, width, height] =
                [7919, 104_729, 1299, 15_485].map(|prime| f64::from(n * prime % 1000));
            [[x, y], [x + width / 10.0, y + height / 20.0]]
        };
        let all: Vec<_> = (0..500).map(|n| (rectangle(n), n)).collect();
        let boxes = Boxes::new(all.clone());

        for wanted in (500..600).map(rectangle) {
            let mut found = Vec::new();
            assert!(!boxes.any(wanted, |&n| {
                found.push(n);
                false
            }));
            found.sort();
            let near = all.iter().filter(|(bounds, _)| overlap(*bounds, wanted));
            assert_eq!(found, near.map(|&(_, n)| n).collect::<Vec<_>>());
        }

        assert!(boxes.any(rectangle(3), |&n| n == 3));
        assert!(!Boxes::<u32>::new(Vec::new()).any(rectangle(3), |_| true));
    }
}
