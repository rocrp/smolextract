//! What the page as a whole looks like: an article, or a page of entries such
//! as a home page, a shop's listing or a list of answers.

use url::Url;

use super::features::{ends_sentence, flag, log};
use crate::source_dom::{self, Kind, SourceDom};

/// Words from which on a Block reads like a paragraph, and like a long one.
const PARAGRAPH: usize = 15;
pub(super) const LONG_BLOCK: usize = 40;
/// A Block with fewer words is a label, a price or a name.
const LABEL: usize = 8;

/// What is known of each Block of a page.
pub(super) struct Page<'a> {
    pub dom: &'a SourceDom<'a>,
    pub texts: &'a [String],
    /// The share of it that is link text.
    pub linked: &'a [f64],
    /// How many of the Candidates hold it, by their shares.
    pub votes: &'a [f64],
    /// Whether it is part of an entry.
    pub in_entry: &'a [bool],
    pub current: &'a [bool],
    pub url: &'a str,
}

impl Page<'_> {
    fn words(&self, counts: impl Fn(usize) -> bool) -> f64 {
        let blocks = self.dom.blocks.iter().enumerate();
        blocks
            .filter(|(at, _)| counts(*at))
            .map(|(_, block)| block.tokens as f64)
            .sum()
    }

    /// The same numbers for every Block of the page.
    pub fn features(&self) -> Vec<f64> {
        let blocks = &self.dom.blocks;
        let kept = self.words(|at| self.current[at]);
        let longest = (0..blocks.len())
            .filter(|at| self.current[*at])
            .map(|at| blocks[at].tokens)
            .max();
        let share =
            |of: &dyn Fn(usize) -> bool| self.words(|at| self.current[at] && of(at)) / kept.max(1.);
        let held = self.words(|at| self.votes[at] >= 0.5);
        let mut features = vec![
            log(kept),
            share(&|at| blocks[at].tokens >= LONG_BLOCK),
            share(&|at| blocks[at].tokens >= PARAGRAPH),
            share(&|at| blocks[at].tokens < LABEL),
            share(&|at| self.in_entry[at]),
            share(&|at| source_dom::element(&blocks[at].node) == Some("p")),
            share(&|at| ends_sentence(&self.texts[at])),
            share(&|at| self.linked[at] > 0.5),
            share(&|at| matches!(blocks[at].kind, Kind::Heading(_))),
            longest.unwrap_or(0) as f64 / kept.max(1.),
            kept / (self.current.iter().filter(|kept| **kept).count() as f64).max(1.),
            held / self.words(|_| true).max(1.),
            self.words(|at| self.votes[at] >= 3.5) / held.max(1.),
        ];
        features.extend(address(self.url));
        features
    }
}

/// A home page has no path, a listing a short one, an article a long name.
fn address(url: &str) -> [f64; 5] {
    let url = Url::parse(url).ok();
    let path = url.as_ref().map_or("", Url::path);
    let names = || path.split('/').filter(|name| !name.is_empty());
    let last = names().next_back().unwrap_or_default();
    [
        names().count() as f64,
        last.chars().count() as f64,
        last.matches(['-', '_']).count() as f64,
        path.chars().filter(char::is_ascii_digit).count() as f64,
        flag(url.as_ref().is_some_and(|url| url.query().is_some())),
    ]
}
