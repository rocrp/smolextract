//! Alignment: which tokens of the Source DOM a Selector's text came from.
//!
//! A Selector copies the page's text in order, leaves parts out and now and
//! then moves one. So the text is matched in three steps, each filling what the
//! step before left open:
//!
//! 1. Runs that occur once in the page and once in the text settle where most
//!    of it came from.
//! 2. Between two settled runs, whole fragments are matched in order. A text
//!    the page repeats goes to the copy next to its settled neighbours.
//! 3. What is left is part of a longer text, or was moved: the longest run wins,
//!    then the one nearest the last match. Runs between the settled neighbours
//!    are tried before the rest of the page.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;

use crate::text::Tokens;

/// How many units in a row make a run worth looking up.
struct Grain {
    /// Once in the page and once in the text: certain.
    anchor: usize,
    /// Whole fragments in a row between two settled runs.
    row: usize,
    /// Between two settled neighbours.
    part: usize,
    /// Anywhere in the page, if it is all of a fragment.
    moved: usize,
    /// Anywhere in the page, as part of a fragment.
    moved_part: usize,
}

const WORDS: Grain = Grain {
    anchor: 4,
    row: 1,
    part: 2,
    moved: 3,
    moved_part: 6,
};
const LETTERS: Grain = Grain {
    anchor: 12,
    row: 8,
    part: 6,
    moved: 8,
    moved_part: 24,
};
/// Limits the quadratic step on pages that repeat one word thousands of times.
const MAX_PLACEMENTS: usize = 1500;
const MAX_COPIES: usize = 64;

/// Tokens are hashes already.
#[derive(Default)]
struct TokenHasher(u64);

impl Hasher for TokenHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unreachable!("only u64 keys are hashed")
    }
    fn write_u64(&mut self, token: u64) {
        self.0 = token.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    }
}

type TokenMap<V> = HashMap<u64, V, BuildHasherDefault<TokenHasher>>;

fn run_key(run: &[u64]) -> u64 {
    run.iter().fold(0, |key, token| {
        (key ^ token)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(23)
    })
}

/// For each token of `source`, whether `text` holds it. `fragments` are the
/// pieces of `source` that belong together, in order and without gaps.
///
/// Selectors run words together where they drop the markup between them, so
/// what is left over is compared again letter by letter.
pub(crate) fn align(source: &Tokens, fragments: &[Range<usize>], text: &Tokens) -> Vec<bool> {
    let (mut used, matched) = match_units(&source.hashes, fragments, &text.hashes, &WORDS);
    let rest: Vec<u64> = (0..text.len())
        .filter(|token| !matched[*token])
        .flat_map(|token| &text.letters[text.letters_of(token)])
        .map(|letter| u64::from(*letter))
        .collect();
    if rest.len() < LETTERS.moved {
        return used;
    }
    let mut letters = Vec::new();
    let mut spans = Vec::new();
    let mut left: Vec<(usize, Range<usize>)> = Vec::new();
    for fragment in fragments {
        let start = letters.len();
        for token in fragment.clone().filter(|token| !used[*token]) {
            let from = letters.len();
            letters.extend(
                source.letters[source.letters_of(token)]
                    .iter()
                    .map(|letter| u64::from(*letter)),
            );
            left.push((token, from..letters.len()));
        }
        if start < letters.len() {
            spans.push(start..letters.len());
        }
    }
    let (found, _) = match_units(&letters, &spans, &rest, &LETTERS);
    for (token, span) in left {
        let length = span.len();
        used[token] = found[span].iter().filter(|found| **found).count() * 2 > length;
    }
    used
}

/// Which units of `source` and of `text` have a counterpart in the other.
fn match_units(
    source: &[u64],
    fragments: &[Range<usize>],
    text: &[u64],
    grain: &Grain,
) -> (Vec<bool>, Vec<bool>) {
    let mut matching = Matching {
        source,
        text,
        grain,
        used: vec![false; source.len()],
        origin: vec![None; text.len()],
    };
    matching.settle_unique_runs();
    matching.fill_between(fragments);
    matching.place_parts();
    matching.place_moved(fragments);
    let matched = matching.origin.iter().map(Option::is_some).collect();
    (matching.used, matched)
}

struct Matching<'a> {
    grain: &'a Grain,
    source: &'a [u64],
    text: &'a [u64],
    used: Vec<bool>,
    /// Where in `source` each token of `text` came from.
    origin: Vec<Option<usize>>,
}

impl Matching<'_> {
    fn is_free(&self, at_source: usize, at_text: usize) -> bool {
        at_source < self.source.len()
            && at_text < self.text.len()
            && self.source[at_source] == self.text[at_text]
            && !self.used[at_source]
            && self.origin[at_text].is_none()
    }

    fn free_run(&self, at_source: usize, at_text: usize) -> usize {
        (0..)
            .take_while(|n| self.is_free(at_source + n, at_text + n))
            .count()
    }

    fn take(&mut self, at_source: usize, at_text: usize, length: usize) {
        for n in 0..length {
            self.used[at_source + n] = true;
            self.origin[at_text + n] = Some(at_source + n);
        }
    }

    fn settle_unique_runs(&mut self) {
        // Position in the text, and in the source; `None` once repeated.
        let mut runs: TokenMap<(Option<usize>, Option<usize>, bool)> = TokenMap::default();
        runs.reserve(self.text.len());
        for (at, run) in self.text.windows(self.grain.anchor).enumerate() {
            runs.entry(run_key(run))
                .and_modify(|seen| seen.0 = None)
                .or_insert((Some(at), None, false));
        }
        for (at, run) in self.source.windows(self.grain.anchor).enumerate() {
            if let Some((_, place, seen)) = runs.get_mut(&run_key(run)) {
                *place = (!*seen).then_some(at);
                *seen = true;
            }
        }
        let mut anchors: Vec<_> = runs
            .into_values()
            .filter_map(|(at_text, at_source, _)| Some((at_text?, at_source?)))
            .collect();
        anchors.sort_unstable();
        for (at_text, at_source) in anchors {
            if self.free_run(at_source, at_text) < self.grain.anchor {
                continue;
            }
            let back = (1..=at_text.min(at_source))
                .take_while(|n| self.is_free(at_source - n, at_text - n))
                .count();
            let length = self.free_run(at_source, at_text);
            self.take(at_source - back, at_text - back, back + length);
        }
    }

    /// The runs of `text` without an origin yet.
    fn gaps(&self) -> Vec<Range<usize>> {
        let mut gaps: Vec<Range<usize>> = Vec::new();
        for (at, origin) in self.origin.iter().enumerate() {
            if origin.is_some() {
                continue;
            }
            match gaps.last_mut() {
                Some(gap) if gap.end == at => gap.end = at + 1,
                _ => gaps.push(at..at + 1),
            }
        }
        gaps
    }

    /// The origins of the tokens on both sides of `gap`.
    fn neighbours(&self, gap: &Range<usize>) -> (Option<usize>, Option<usize>) {
        (
            gap.start.checked_sub(1).and_then(|at| self.origin[at]),
            self.origin.get(gap.end).copied().flatten(),
        )
    }

    fn window(&self, gap: &Range<usize>) -> Range<usize> {
        let (before, after) = self.neighbours(gap);
        before.map_or(0, |at| at + 1)..after.unwrap_or(self.source.len())
    }

    fn fill_between(&mut self, fragments: &[Range<usize>]) {
        for gap in self.gaps() {
            let window = self.window(&gap);
            if window.is_empty() {
                continue;
            }
            let (before, after) = self.neighbours(&gap);
            let first = fragments.partition_point(|fragment| fragment.start < window.start);
            let last = fragments.partition_point(|fragment| fragment.end <= window.end);
            if first >= last {
                continue;
            }
            let fragments = &fragments[first..last];
            let mut chain = self.best_chain(fragments, gap, before.is_some(), after.is_some());
            chain.reverse();
            let in_a_row = |a: &(usize, usize), b: &(usize, usize)| {
                b.0 == a.0 + 1 && b.1 == a.1 + fragments[a.0].len()
            };
            for row in chain.chunk_by(in_a_row) {
                let length: usize = row.iter().map(|(index, _)| fragments[*index].len()).sum();
                if length < self.grain.row {
                    continue;
                }
                for &(index, at_text) in row {
                    self.take(fragments[index].start, at_text, fragments[index].len());
                }
            }
        }
    }

    /// The in-order placement of whole fragments in `gap` that covers the most
    /// text, and among equals the one that skips the fewest fragments. Last first.
    fn best_chain(
        &self,
        fragments: &[Range<usize>],
        gap: Range<usize>,
        settled_before: bool,
        settled_after: bool,
    ) -> Vec<(usize, usize)> {
        let mut starting: TokenMap<Vec<usize>> = TokenMap::default();
        for at in gap.clone() {
            starting.entry(self.text[at]).or_default();
        }
        for (index, fragment) in fragments.iter().enumerate() {
            if fragment.len() <= gap.len()
                && !self.used[fragment.start]
                && let Some(list) = starting.get_mut(&self.source[fragment.start])
            {
                list.push(index);
            }
        }
        let mut placements = Vec::new();
        'text: for at in gap.clone() {
            for &index in &starting[&self.text[at]] {
                let fragment = fragments[index].clone();
                let end = at + fragment.len();
                if end <= gap.end && self.source[fragment] == self.text[at..end] {
                    placements.push((at, end, index));
                    if placements.len() == MAX_PLACEMENTS {
                        break 'text;
                    }
                }
            }
        }

        let near = |skipped: usize| 0.5 / (1 + skipped) as f64;
        let mut best: Vec<(f64, Option<usize>)> = Vec::with_capacity(placements.len());
        for (n, &(at, end, index)) in placements.iter().enumerate() {
            let alone = if settled_before { near(index) } else { 0.0 };
            let (score, previous) = placements[..n]
                .iter()
                .zip(&best)
                .enumerate()
                .filter(|(_, ((_, other_end, other), _))| *other_end <= at && *other < index)
                .map(|(m, ((_, _, other), (score, _)))| (score + near(index - other - 1), Some(m)))
                .fold((alone, None), |a, b| if b.0 > a.0 { b } else { a });
            best.push((score + (end - at) as f64, previous));
        }
        let total = |n: usize| {
            let skipped = fragments.len() - 1 - placements[n].2;
            best[n].0 + if settled_after { near(skipped) } else { 0.0 }
        };
        let mut chain = Vec::new();
        let mut next = (0..placements.len()).max_by(|a, b| total(*a).total_cmp(&total(*b)));
        while let Some(n) = next {
            chain.push((placements[n].2, placements[n].0));
            next = best[n].1;
        }
        chain
    }

    /// Match parts of fragments, in order, between two settled neighbours.
    fn place_parts(&mut self) {
        let part = self.grain.part;
        for gap in self.gaps() {
            let mut window = self.window(&gap);
            let is_open_ended = matches!(self.neighbours(&gap), (None, _) | (_, None));
            if window.is_empty() || is_open_ended || gap.len() < part {
                continue;
            }
            let mut copies: TokenMap<Vec<usize>> = TokenMap::default();
            for run in self.text[gap.clone()].windows(part) {
                copies.entry(run_key(run)).or_default();
            }
            for (at, run) in self.source[window.clone()].windows(part).enumerate() {
                if let Some(list) = copies.get_mut(&run_key(run)) {
                    list.push(window.start + at);
                }
            }
            let mut at = gap.start;
            while at + part <= gap.end {
                let list = &copies[&run_key(&self.text[at..at + part])];
                let first = list.partition_point(|copy| *copy < window.start);
                let found = list[first..]
                    .iter()
                    .take(MAX_COPIES)
                    .map(|&copy| (self.free_run(copy, at), copy))
                    .max_by_key(|&(length, copy)| (length, usize::MAX - copy));
                match found {
                    Some((length, copy)) if length >= part => {
                        self.take(copy, at, length);
                        window.start = copy + length;
                        at += length;
                    }
                    _ => at += 1,
                }
            }
        }
    }

    fn place_moved(&mut self, fragments: &[Range<usize>]) {
        let Grain {
            moved, moved_part, ..
        } = *self.grain;
        let gaps = self.gaps();
        let mut copies: TokenMap<Vec<usize>> = TokenMap::default();
        for gap in &gaps {
            for run in self.text[gap.clone()].windows(moved) {
                copies.entry(run_key(run)).or_default();
            }
        }
        if copies.is_empty() {
            return;
        }
        for (at, run) in self.source.windows(moved).enumerate() {
            if !self.used[at]
                && let Some(list) = copies.get_mut(&run_key(run))
            {
                list.push(at);
            }
        }
        for gap in gaps {
            let mut near = gap
                .start
                .checked_sub(1)
                .and_then(|at| self.origin[at])
                .unwrap_or(0);
            let mut at = gap.start;
            while at + moved <= gap.end {
                let list = &copies[&run_key(&self.text[at..at + moved])];
                // The copies are in order: look at those around the last match.
                let middle = list.partition_point(|copy| *copy < near);
                let around = middle.saturating_sub(MAX_COPIES / 2)
                    ..(middle + MAX_COPIES / 2).min(list.len());
                let found = list[around]
                    .iter()
                    .map(|&copy| (self.free_run(copy, at), copy))
                    .max_by_key(|&(length, copy)| (length, usize::MAX - copy.abs_diff(near)));
                match found {
                    Some((length, copy))
                        if length >= moved_part
                            || (length >= moved
                                && is_whole_fragment(fragments, copy..copy + length)) =>
                    {
                        self.take(copy, at, length);
                        near = copy + length;
                        at += length;
                    }
                    _ => at += 1,
                }
            }
        }
    }
}

fn is_whole_fragment(fragments: &[Range<usize>], run: Range<usize>) -> bool {
    let first = fragments.partition_point(|fragment| fragment.start < run.start);
    fragments
        .get(first)
        .is_some_and(|fragment| fragment.start == run.start && fragment.end <= run.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Tokenizer;

    /// Align `text` with a page whose fragments are given one per string, and
    /// return the fragments matched whole.
    fn matched(page: &[&str], text: &str) -> Vec<usize> {
        let mut tokenizer = Tokenizer::default();
        let mut fragments = Vec::new();
        for piece in page {
            let start = tokenizer.count();
            tokenizer.feed(piece);
            tokenizer.end_word();
            fragments.push(start..tokenizer.count());
        }
        let mut words = Tokenizer::default();
        words.feed(text);
        let used = align(&tokenizer.finish(), &fragments, &words.finish());
        (0..page.len())
            .filter(|&n| used[fragments[n].clone()].iter().all(|used| *used))
            .collect()
    }

    const PLANS: &str = "Our plans differ in storage and support";
    const LIMITS: &str = "Every plan has a limit on the number of projects";

    #[test]
    fn a_repeated_heading_goes_to_the_copy_beside_its_text() {
        // The menu says "Pricing" too, and comes first.
        let page = [
            "Home", "Pricing", "Blog", "Pricing", PLANS, "Pricing", "Terms",
        ];
        assert_eq!(matched(&page, &format!("Pricing {PLANS}")), [3, 4]);
        assert_eq!(matched(&page, &format!("{PLANS} Pricing")), [4, 5]);
    }

    #[test]
    fn a_repeated_text_between_two_others_stays_between_them() {
        let page = ["Reply", PLANS, "Reply", "Share", "Reply", LIMITS, "Reply"];
        assert_eq!(
            matched(&page, &format!("{PLANS} Reply {LIMITS}")),
            [1, 2, 5]
        );
    }

    #[test]
    fn a_page_that_holds_everything_twice_is_matched_as_one_copy() {
        let review = "Great app but it crashes when a large model opens";
        let page = [
            "Reviews",
            "Ann",
            review,
            "Bob",
            "Works well",
            "All reviews",
            "Ann",
            review,
            "Bob",
            "Works well",
        ];
        let copy = matched(&page, &format!("Ann {review} Bob Works well"));
        assert!(copy == [1, 2, 3, 4] || copy == [6, 7, 8, 9], "{copy:?}");
        assert_eq!(
            matched(&page, &format!("All reviews Ann {review} Bob Works well")),
            [5, 6, 7, 8, 9]
        );
    }

    #[test]
    fn a_text_the_selector_moved_is_still_found() {
        let page = [PLANS, "Size Price 10 GB 5", LIMITS];
        assert_eq!(
            matched(&page, &format!("{PLANS} {LIMITS} Size Price 10 GB 5")),
            [0, 1, 2]
        );
    }

    #[test]
    fn words_the_selector_ran_together_are_still_found() {
        let page = [
            "Home",
            "The Shawshank Redemption",
            "1994",
            "2h 22m",
            "Rated R",
            LIMITS,
        ];
        assert_eq!(
            matched(&page, "The ShawshankRedemption19942h 22mRated R"),
            [1, 2, 3, 4]
        );
    }

    #[test]
    fn text_the_page_does_not_hold_matches_nothing() {
        assert_eq!(
            matched(&["Home", PLANS], "Entirely different words here"),
            [0; 0]
        );
        assert_eq!(matched(&[], PLANS), [0; 0]);
        assert_eq!(matched(&["Home"], ""), [0; 0]);
    }
}
