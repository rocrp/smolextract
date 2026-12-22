//! Boosted decision trees, as `training/train.py` writes them.
//!
//! Little-endian: the number of features and of trees as `u16`, the score to
//! start from as `f32`, then each tree as its number of nodes (`u8`) and the
//! nodes. A node is a feature, the nodes to its left and right (`u8` each) and
//! an `f32`: the greatest value that goes left, or the score of a leaf.

use std::sync::LazyLock;

const LEAF: u8 = u8::MAX;

struct Node {
    feature: u8,
    left: u8,
    right: u8,
    value: f32,
}

pub(super) struct Trees {
    pub features: usize,
    start: f32,
    trees: Vec<Vec<Node>>,
}

pub(super) static BLOCKS: LazyLock<Trees> =
    LazyLock::new(|| Trees::read(include_bytes!("blocks.bin")).expect("blocks.bin is whole"));

impl Trees {
    fn read(mut bytes: &[u8]) -> Option<Self> {
        fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
            let (taken, rest) = bytes.split_first_chunk()?;
            *bytes = rest;
            Some(*taken)
        }
        let features = u16::from_le_bytes(take(&mut bytes)?).into();
        let count = u16::from_le_bytes(take(&mut bytes)?);
        let start = f32::from_le_bytes(take(&mut bytes)?);
        let mut trees = Vec::with_capacity(count.into());
        for _ in 0..count {
            let [nodes] = take(&mut bytes)?;
            let mut tree = Vec::with_capacity(nodes.into());
            for _ in 0..nodes {
                let [feature, left, right] = take(&mut bytes)?;
                let value = f32::from_le_bytes(take(&mut bytes)?);
                tree.push(Node {
                    feature,
                    left,
                    right,
                    value,
                });
            }
            trees.push(tree);
        }
        bytes.is_empty().then_some(Self {
            features,
            start,
            trees,
        })
    }

    /// Above zero for a Block to keep.
    pub fn score(&self, row: &[f32]) -> f32 {
        debug_assert_eq!(row.len(), self.features);
        let leaf = |tree: &Vec<Node>| {
            let mut node = &tree[0];
            while node.feature != LEAF {
                let goes_left = row[usize::from(node.feature)] <= node.value;
                node = &tree[usize::from(if goes_left { node.left } else { node.right })];
            }
            node.value
        };
        self.start + self.trees.iter().map(leaf).sum::<f32>()
    }
}
