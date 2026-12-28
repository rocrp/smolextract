//! The Selector that has the last word: a small model that has seen which
//! Blocks people kept, and goes by the page's markup and by what the
//! Candidates chose.

use std::collections::HashMap;

use scraper::Html;

use crate::selection;
use crate::source_dom::SourceDom;

mod features;
mod page;
mod trees;

/// From this many words on, a Selection the model largely agrees with is only
/// added to. The model leaves out single steps of long documents, which a
/// reader cannot notice.
const LONG: usize = 3000;
const AGREEMENT: f64 = 0.6;
const DRASTIC: usize = 10;
/// How far below zero the mean score of like-shaped Blocks may be before the
/// model is believed that they are Chrome.
const DOUBT: f64 = 0.5;

fn rows(
    doc: &Html,
    dom: &SourceDom,
    evidence: &[Option<String>; 4],
    current: &[bool],
    url: &str,
) -> Vec<Vec<f32>> {
    let shares = evidence
        .each_ref()
        .map(|evidence| Some(selection::shares(dom, evidence.as_ref()?)));
    features::features(doc, dom, &shares, current, url)
}

/// Which Blocks to keep, given the `evidence` of the four Candidates and the
/// `current` Selection. That one stands when the model would keep next to nothing.
pub(crate) fn select(
    doc: &Html,
    dom: &SourceDom,
    evidence: &[Option<String>; 4],
    current: Vec<bool>,
    url: &str,
) -> Vec<bool> {
    let trees = &*trees::BLOCKS;
    let scores: Vec<f32> = rows(doc, dom, evidence, &current, url)
        .iter()
        .map(|row| trees.score(row))
        .collect();
    let mut kept: Vec<bool> = scores.iter().map(|score| *score > 0.).collect();
    keep_entries(dom, &scores, &mut kept, &current);
    if is_drastic(dom, &kept, &current) {
        return current;
    }
    add_to_long(dom, &mut kept, &current);
    selection::complete(dom, &mut kept);
    kept
}

/// Like-shaped Blocks stay together: those the `current` Selection holds are
/// kept unless the model is fairly sure of them on average. Taken one by one,
/// the cards and answers it slightly doubts would leave holes in a page.
fn keep_entries(dom: &SourceDom, scores: &[f32], kept: &mut [bool], current: &[bool]) {
    let outlines: Vec<u64> = dom.blocks.iter().map(features::outline).collect();
    let mut alike: HashMap<u64, (usize, f64, f64)> = HashMap::new();
    for ((outline, block), score) in outlines.iter().zip(&dom.blocks).zip(scores) {
        let weight = features::log(block.tokens as f64);
        let (blocks, weights, sum) = alike.entry(*outline).or_default();
        *blocks += 1;
        *weights += weight;
        *sum += weight * f64::from(*score);
    }
    for (at, outline) in outlines.iter().enumerate() {
        let (blocks, weights, sum) = alike[outline];
        kept[at] |= current[at] && blocks >= features::ENTRIES && sum >= -DOUBT * weights;
    }
}

fn words(dom: &SourceDom, keeps: impl Fn(usize) -> bool) -> usize {
    let blocks = dom.blocks.iter().enumerate();
    blocks
        .filter(|(at, _)| keeps(*at))
        .map(|(_, block)| block.tokens)
        .sum()
}

/// Whether the model leaves a tenth of the `current` Selection or less. It is
/// wrong about as often as right then, and lost content is the worse mistake.
fn is_drastic(dom: &SourceDom, kept: &[bool], current: &[bool]) -> bool {
    words(dom, |at| kept[at]) * DRASTIC <= words(dom, |at| current[at])
}

fn add_to_long(dom: &SourceDom, kept: &mut [bool], current: &[bool]) {
    let before = words(dom, |at| current[at]);
    let agreed = words(dom, |at| current[at] && kept[at]);
    if before >= LONG && agreed as f64 >= before as f64 * AGREEMENT {
        for (kept, current) in kept.iter_mut().zip(current) {
            *kept |= current;
        }
    }
}

/// The model's view of a page, for `training/`.
#[cfg(feature = "training")]
pub struct Observation {
    pub rows: Vec<Vec<f32>>,
    /// The words of each Block.
    pub words: Vec<usize>,
    /// The share of each Block's words that the reference text holds.
    pub reference: Vec<f64>,
    pub current: Vec<bool>,
    /// What the built-in model says of each Block.
    pub scores: Vec<f32>,
}

#[cfg(feature = "training")]
pub fn observe(html: &str, url: &str, reference: &str) -> Option<Observation> {
    let repaired = crate::repair::repair(html);
    let choice = crate::select::choose(&repaired, url, None)?;
    let doc = crate::source_dom::parse(&repaired);
    let dom = SourceDom::new(&doc);
    let current = selection::select(&dom, &choice.chosen.evidence);
    let rows = rows(&doc, &dom, &choice.evidence, &current, url);
    let trees = &*trees::BLOCKS;
    let scores = rows
        .iter()
        .map(|row| {
            if row.len() == trees.features {
                trees.score(row)
            } else {
                f32::NAN
            }
        })
        .collect();
    Some(Observation {
        scores,
        rows,
        words: dom.blocks.iter().map(|block| block.tokens).collect(),
        reference: selection::shares(&dom, reference),
        current,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long_page(items: usize) -> String {
        let item = "<li>Wait until the queue is empty, then write the next entry to the file.</li>";
        format!("<main><h1>Steps</h1><ol>{}</ol></main>", item.repeat(items))
    }

    #[test]
    fn a_long_selection_is_only_added_to() {
        let doc = crate::source_dom::parse(&long_page(400));
        let dom = SourceDom::new(&doc);
        let mut kept = vec![true; dom.blocks.len()];
        for step in (0..kept.len()).step_by(3) {
            kept[step] = false;
        }
        let current = vec![true; dom.blocks.len()];

        add_to_long(&dom, &mut kept, &current);

        assert_eq!(kept, current);
    }

    #[test]
    fn a_short_selection_is_the_models_to_cut() {
        let doc = crate::source_dom::parse(&long_page(20));
        let dom = SourceDom::new(&doc);
        let mut kept = vec![true; dom.blocks.len()];
        kept[3] = false;
        let expected = kept.clone();

        add_to_long(&dom, &mut kept, &vec![true; dom.blocks.len()]);

        assert_eq!(kept, expected);
    }

    #[test]
    fn a_page_is_not_cut_down_to_a_tenth() {
        let doc = crate::source_dom::parse(&long_page(40));
        let dom = SourceDom::new(&doc);
        let current = vec![true; dom.blocks.len()];
        let first =
            |count: usize| -> Vec<bool> { (0..current.len()).map(|at| at < count).collect() };

        assert!(is_drastic(&dom, &first(0), &current));
        assert!(is_drastic(&dom, &first(4), &current));
        assert!(!is_drastic(&dom, &first(10), &current));
    }

    #[test]
    fn the_model_was_trained_on_these_features() {
        let doc = crate::source_dom::parse("<p>One line.</p>");
        let dom = SourceDom::new(&doc);
        let rows = rows(&doc, &dom, &[None, None, None, None], &[false], "");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), trees::BLOCKS.features);
    }
}
