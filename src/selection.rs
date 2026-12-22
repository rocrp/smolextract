//! The Selection a Selector's text stands for.

use crate::align::align;
use crate::source_dom::{Kind, SourceDom};
use crate::text::{Tokenizer, Tokens, html_unescape};

/// A Block is kept when the Selector kept this share of its words. Low, since a
/// Selector often keeps only the link in a line, and losing the line is worse
/// than keeping one too many.
const TEXT_SHARE: f64 = 0.2;
/// Or when it kept this many of them: a Block can be a whole article that is
/// broken into lines only by `<br>`.
const TEXT_ENOUGH: usize = 25;
/// Selectors mangle code and tables, so less of one shows that it was chosen.
const WHOLE_SHARE: f64 = 0.3;
/// How many dropped words may stand between a heading and the content it is
/// kept for. A site's name is a heading too, with its whole menu in between.
const HEADING_REACH: usize = 60;

regex!(
    LINK_TARGET_RE,
    r#"\]\((?:<[^>\n]*>|(?:\\.|\([^()\n]*\)|[^()\s\\])*)(?: "[^\n]*?")?\)"#
);
regex!(IMAGE_RE, r"!\[[^\]\n]*\]\([^)\n]*\)");
regex!(LIST_NUMBER_RE, r"(?m)^\s*\d+\.\s");

/// The words of a Selector's Markdown, without what Markdown adds to them.
fn evidence_tokens(markdown: &str) -> Tokens {
    let text = IMAGE_RE.replace_all(markdown, " ");
    let text = LINK_TARGET_RE.replace_all(&text, "");
    let text = LIST_NUMBER_RE.replace_all(&text, "");
    // An opening bracket is dropped like the target: `a[b](c)` is one word.
    let text = html_unescape(&text.replace("<br>", " "));
    let mut tokenizer = Tokenizer::default();
    tokenizer.feed(&text);
    tokenizer.finish()
}

/// How many words of each Block a Selector's Markdown holds.
fn found(dom: &SourceDom, evidence: &str) -> Vec<usize> {
    let fragments: Vec<_> = dom.fragments.iter().map(|f| f.tokens.clone()).collect();
    let used = align(&dom.tokens, &fragments, &evidence_tokens(evidence));
    let mut found = vec![0; dom.blocks.len()];
    for fragment in &dom.fragments {
        found[fragment.block] += used[fragment.tokens.clone()]
            .iter()
            .filter(|used| **used)
            .count();
    }
    found
}

/// The same as a share of the Block, 0 for one without words.
pub(crate) fn shares(dom: &SourceDom, evidence: &str) -> Vec<f64> {
    dom.blocks
        .iter()
        .zip(found(dom, evidence))
        .map(|(block, found)| found as f64 / block.tokens.max(1) as f64)
        .collect()
}

/// Which Blocks of `dom` are kept, given the Markdown of the chosen Selector.
pub(crate) fn select(dom: &SourceDom, evidence: &str) -> Vec<bool> {
    let found = found(dom, evidence);
    let mut kept: Vec<bool> = dom
        .blocks
        .iter()
        .zip(&found)
        .map(|(block, &found)| {
            let share = match block.kind {
                Kind::Code | Kind::Table => WHOLE_SHARE,
                Kind::Text | Kind::Heading(_) => TEXT_SHARE,
            };
            found > 0 && (found as f64 >= block.tokens as f64 * share || found >= TEXT_ENOUGH)
        })
        .collect();
    keep_unsure(dom, &found, &mut kept);
    keep_headings(dom, &mut kept);
    kept
}

/// Add to a Selection that was made Block by Block what belongs to it.
pub(crate) fn complete(dom: &SourceDom, kept: &mut [bool]) {
    keep_unsure(dom, &vec![0; dom.blocks.len()], kept);
    keep_headings(dom, kept);
}

/// A Block without words, such as `* * *` or `{}`, cannot be found in any
/// text. It is kept when the Blocks on both sides are. Of a table a Selector may
/// copy only the header, so there one side is enough.
fn keep_unsure(dom: &SourceDom, found: &[usize], kept: &mut [bool]) {
    let mut before = false;
    let mut unsure = Vec::new();
    for (at, block) in dom.blocks.iter().enumerate() {
        let is_part = matches!(block.kind, Kind::Code | Kind::Table) && found[at] > 0;
        if block.tokens == 0 || (is_part && !kept[at]) {
            unsure.push(at);
            continue;
        }
        for unsure in unsure.drain(..) {
            kept[unsure] = if found[unsure] > 0 {
                before || kept[at]
            } else {
                before && kept[at]
            };
        }
        before = kept[at];
    }
}

/// Keep each heading that has kept content under it: before the next heading
/// of its level, close by, and not across the edge of a menu or footer.
fn keep_headings(dom: &SourceDom, kept: &mut [bool]) {
    // Backwards, so that a heading sees whether the ones under it are kept.
    for heading in (0..dom.blocks.len()).rev() {
        let Kind::Heading(level) = dom.blocks[heading].kind else {
            continue;
        };
        if kept[heading] || dom.blocks[heading].tokens == 0 {
            continue;
        }
        let mut dropped = 0;
        for under in heading + 1..dom.blocks.len() {
            let block = &dom.blocks[under];
            if matches!(block.kind, Kind::Heading(other) if other <= level) {
                break;
            }
            if kept[under] {
                let chrome = dom.blocks[heading].chrome;
                kept[heading] = chrome.is_none() || chrome == block.chrome;
                break;
            }
            dropped += block.tokens;
            if dropped > HEADING_REACH {
                break;
            }
        }
    }
}
