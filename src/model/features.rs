//! What the model is told about each Block. `training/train.py` reads the same
//! numbers, so a change here needs a new `blocks.bin`.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use ego_tree::{NodeId, NodeRef};
use scraper::{Html, Node};

use super::page::{LONG_BLOCK, Page};
use crate::source_dom::{self, BlockNode, Kind, SourceDom};

/// Parts of an element's name, id, class or role that hint at its purpose.
const HINTS: &[&str] = &[
    "nav",
    "menu",
    "foot",
    "head",
    "side",
    "comment",
    "reply",
    "related",
    "share",
    "social",
    "cookie",
    "breadcrumb",
    "content",
    "article",
    "main",
    "post",
    "body",
    "entry",
    "product",
    "card",
    "list",
    "author",
    "meta",
    "tag",
    "toc",
    "modal",
    "popup",
    "banner",
    "promo",
    "ad-",
    "subscribe",
    "code",
    "tab",
    "recommend",
    "widget",
    "login",
    "search",
    "title",
    "desc",
    "copyright",
    "language",
];
const CONTAINERS: &[&str] = &[
    "nav", "header", "footer", "aside", "main", "article", "form", "table", "ul", "ol", "dl",
    "figure", "details",
];
const TAGS: &[&str] = &[
    "p",
    "li",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "td",
    "th",
    "pre",
    "blockquote",
    "dt",
    "dd",
    "figcaption",
    "section",
    "article",
    "summary",
    "table",
    "span",
    "a",
    "body",
    "main",
    "form",
    "label",
    "button",
];
/// Blocks looked at on their own before and after each one.
const NEIGHBOURS: [isize; 6] = [-3, -2, -1, 1, 2, 3];
/// How far the averages around a Block reach to each side.
const WINDOWS: [usize; 3] = [3, 10, 30];
/// Blocks are alike when this many elements, from their own outwards, are.
const LIKENESS: [usize; 2] = [1, 3];
/// From this many on, elements of one shape in one parent are entries: the
/// cards of a home page, the rows of a listing, questions with their answers.
pub(super) const ENTRIES: usize = 3;
/// Blocks are alike in outline when this many elements outwards have one shape.
const OUTLINE: usize = 3;

/// The share of a Block kept by each of the four Candidates, whether the
/// current Selection keeps it, and the share of it that is link text.
const SIGNALS: usize = 6;
const LINKED: usize = 5;
type Signals = [f64; SIGNALS];

/// An element as the features see it.
struct Element {
    hints: u64,
    container: Option<usize>,
    signature: u64,
    /// The same for all elements of one shape in one parent.
    siblings: u64,
}

/// The name of an element and its classes. Classes with a digit in them often
/// number the entries, so they do not count.
fn shape(node: &NodeRef<Node>) -> Option<u64> {
    let element = node.value().as_element()?;
    let mut hasher = DefaultHasher::new();
    element.name().hash(&mut hasher);
    let classes = element.attr("class").unwrap_or_default();
    for class in classes.split_whitespace() {
        if !class.contains(|c: char| c.is_ascii_digit()) {
            class.hash(&mut hasher);
        }
    }
    Some(hasher.finish())
}

/// The same for Blocks that play the same part in entries of the same kind.
pub(super) fn outline(block: &BlockNode) -> u64 {
    let mut hasher = DefaultHasher::new();
    std::iter::once(block.node)
        .chain(block.node.ancestors())
        .filter_map(|node| shape(&node))
        .take(OUTLINE)
        .for_each(|shape| shape.hash(&mut hasher));
    hasher.finish()
}

impl Element {
    fn new(node: &NodeRef<Node>) -> Option<Self> {
        let element = node.value().as_element()?;
        let attribute = |name| element.attr(name).unwrap_or_default();
        let name = element.name();
        let described = format!(
            "{name} {} {} {}",
            attribute("id"),
            attribute("class"),
            attribute("role")
        )
        .to_lowercase();
        let hints = HINTS
            .iter()
            .enumerate()
            .filter(|(_, hint)| described.contains(**hint))
            .fold(0, |hints, (at, _)| hints | 1 << at);
        let mut hasher = DefaultHasher::new();
        described.hash(&mut hasher);
        let mut siblings = DefaultHasher::new();
        node.parent().map(|parent| parent.id()).hash(&mut siblings);
        shape(node).hash(&mut siblings);
        Some(Self {
            hints,
            container: CONTAINERS.iter().position(|container| *container == name),
            signature: hasher.finish(),
            siblings: siblings.finish(),
        })
    }
}

/// Averages of the signals over some Blocks, by words.
#[derive(Clone, Copy, Default)]
struct Sum {
    blocks: f64,
    tokens: f64,
    signals: Signals,
}

impl Sum {
    fn add(&mut self, tokens: f64, signals: &Signals) {
        self.blocks += 1.;
        self.tokens += tokens;
        for (sum, signal) in self.signals.iter_mut().zip(signals) {
            *sum += signal * tokens;
        }
    }

    fn since(&self, earlier: &Self) -> Self {
        let mut difference = *self;
        difference.blocks -= earlier.blocks;
        difference.tokens -= earlier.tokens;
        for (sum, earlier) in difference.signals.iter_mut().zip(&earlier.signals) {
            *sum -= earlier;
        }
        difference
    }

    fn means(&self) -> impl Iterator<Item = f64> + '_ {
        self.signals.iter().map(|sum| sum / self.tokens.max(1.))
    }
}

/// Elements of one shape in one parent, and the Blocks in them.
#[derive(Default)]
struct Siblings {
    members: usize,
    sum: Sum,
    headings: f64,
    long: f64,
}

impl Siblings {
    fn features(&self, distance: usize, page: &Sum) -> impl Iterator<Item = f64> + '_ {
        let members = self.members as f64;
        [
            distance as f64,
            log(members),
            log(self.sum.tokens),
            log(self.sum.tokens / members),
            self.sum.blocks / members,
            self.headings / members,
            self.long / self.sum.tokens.max(1.),
            self.sum.tokens / page.tokens.max(1.),
        ]
        .into_iter()
        .chain(self.sum.means())
    }
}

pub(super) fn log(count: f64) -> f64 {
    count.ln_1p()
}

pub(super) fn flag(is: bool) -> f64 {
    f64::from(u8::from(is))
}

pub(super) fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .ends_with(['.', '。', '!', '！', '?', '？', ':', '：', '…'])
}

/// Letters of each Block, and those of them inside links.
fn letters(doc: &Html, dom: &SourceDom) -> Vec<(f64, f64)> {
    let blocks: HashMap<NodeId, usize> = dom
        .blocks
        .iter()
        .enumerate()
        .map(|(at, block)| (block.node.id(), at))
        .collect();
    let mut letters = vec![(0., 0.); dom.blocks.len()];
    for node in doc.tree.root().descendants() {
        let Node::Text(text) = node.value() else {
            continue;
        };
        let count = text.chars().filter(|c| !c.is_whitespace()).count() as f64;
        let (mut block, mut linked, mut skipped) = (None, false, false);
        for around in node.ancestors() {
            block = block.or_else(|| blocks.get(&around.id()).copied());
            if let Some(name) = source_dom::element(&around) {
                linked |= name == "a";
                skipped |= source_dom::is_skipped(name);
            }
        }
        if let Some(block) = block
            && !skipped
        {
            letters[block].0 += count;
            letters[block].1 += if linked { count } else { 0. };
        }
    }
    letters
}

/// One row for each Block of `dom`, all of the same length.
///
/// `candidates` holds the share of each Block that precision, recall,
/// readability and semantic kept, or nothing for one that found no content.
pub(super) fn features(
    doc: &Html,
    dom: &SourceDom,
    candidates: &[Option<Vec<f64>>; 4],
    current: &[bool],
    url: &str,
) -> Vec<Vec<f32>> {
    let count = dom.blocks.len();
    let letters = letters(doc, dom);
    let mut texts = vec![String::new(); count];
    for (block, text) in dom.texts(&vec![true; count]) {
        texts[block] = text;
    }
    let mut repeats: HashMap<&str, f64> = HashMap::new();
    for text in &texts {
        *repeats.entry(text).or_default() += 1.;
    }

    let tokens: Vec<f64> = dom.blocks.iter().map(|b| b.tokens as f64).collect();
    let signals: Vec<Signals> = (0..count)
        .map(|at| {
            let mut signals = [0.; SIGNALS];
            for (signal, shares) in signals.iter_mut().zip(candidates) {
                *signal = shares.as_ref().map_or(0., |shares| shares[at]);
            }
            signals[4] = flag(current[at]);
            signals[LINKED] = letters[at].1 / letters[at].0.max(1.);
            signals
        })
        .collect();
    let mut before = vec![Sum::default(); count + 1];
    for at in 0..count {
        before[at + 1] = before[at];
        before[at + 1].add(tokens[at], &signals[at]);
    }
    let page = before[count];

    let mut elements: HashMap<NodeId, Element> = HashMap::new();
    let paths: Vec<Vec<NodeId>> = dom
        .blocks
        .iter()
        .map(|block| {
            std::iter::once(block.node)
                .chain(block.node.ancestors())
                .filter(|node| {
                    elements.contains_key(&node.id())
                        || Element::new(node)
                            .is_some_and(|element| elements.insert(node.id(), element).is_none())
                })
                .map(|node| node.id())
                .collect()
        })
        .collect();
    let likeness = |at: usize, reach: usize| {
        let path = paths[at].iter().take(reach);
        let signatures: Vec<_> = path.map(|id| elements[id].signature).collect();
        (reach, signatures)
    };
    let mut alike: HashMap<_, Sum> = HashMap::new();
    for at in 0..count {
        for reach in LIKENESS {
            let sum = alike.entry(likeness(at, reach)).or_default();
            sum.add(tokens[at], &signals[at]);
        }
    }
    let mut siblings: HashMap<u64, Siblings> = HashMap::new();
    for element in elements.values() {
        siblings.entry(element.siblings).or_default().members += 1;
    }
    for at in 0..count {
        for id in &paths[at] {
            let siblings = siblings.entry(elements[id].siblings).or_default();
            siblings.sum.add(tokens[at], &signals[at]);
            siblings.headings += flag(matches!(dom.blocks[at].kind, Kind::Heading(_)));
            if dom.blocks[at].tokens >= LONG_BLOCK {
                siblings.long += tokens[at];
            }
        }
    }
    // The entries each Block is in, from the innermost outwards.
    let entries: Vec<Vec<(usize, &Siblings)>> = paths
        .iter()
        .map(|path| {
            let around = path.iter().map(|id| &siblings[&elements[id].siblings]);
            let around = around.enumerate().skip(1);
            around.filter(|(_, s)| s.members >= ENTRIES).collect()
        })
        .collect();
    let about = Page {
        dom,
        texts: &texts,
        linked: &signals.iter().map(|s| s[LINKED]).collect::<Vec<_>>(),
        votes: &signals
            .iter()
            .map(|s| s[..4].iter().sum())
            .collect::<Vec<_>>(),
        in_entry: &entries.iter().map(|e| !e.is_empty()).collect::<Vec<_>>(),
        current,
        url,
    }
    .features();

    (0..count)
        .map(|at| {
            let block = &dom.blocks[at];
            let text = texts[at].trim();
            let mut row = vec![
                match block.kind {
                    Kind::Text => 0.,
                    Kind::Heading(level) => f64::from(level),
                    Kind::Code => 7.,
                    Kind::Table => 8.,
                },
                source_dom::element(&block.node)
                    .and_then(|name| TAGS.iter().position(|tag| *tag == name))
                    .map_or(-1., |tag| tag as f64),
                log(tokens[at]),
                log(letters[at].0),
                at as f64 / count as f64,
                before[at].tokens / page.tokens.max(1.),
                log(count as f64),
                log(page.tokens),
                paths[at].len() as f64,
                repeats[texts[at].as_str()],
                flag(ends_sentence(text)),
                flag(text.starts_with(char::is_uppercase)),
                text.chars().filter(char::is_ascii_digit).count() as f64 / letters[at].0.max(1.),
                flag(text.contains('©')),
                flag(block.chrome.is_some()),
            ];
            // How many elements out the nearest one with each hint is.
            let distance = |matches: &dyn Fn(&Element) -> bool| {
                let nearest = paths[at].iter().position(|id| matches(&elements[id]));
                nearest.map_or(-1., |distance| distance as f64)
            };
            row.extend((0..HINTS.len()).map(|hint| distance(&|e| e.hints >> hint & 1 == 1)));
            row.extend((0..CONTAINERS.len()).map(|c| distance(&|e| e.container == Some(c))));
            row.extend(signals[at]);
            row.extend(candidates.iter().map(|shares| flag(shares.is_some())));
            row.extend(page.means());
            for offset in NEIGHBOURS {
                match at.checked_add_signed(offset).filter(|next| *next < count) {
                    Some(next) => row.extend([
                        log(tokens[next]),
                        signals[next][LINKED],
                        signals[next][..4].iter().sum(),
                    ]),
                    None => row.extend([-1.; 3]),
                }
            }
            for reach in WINDOWS {
                let end = (at + reach + 1).min(count);
                let around = before[end].since(&before[at.saturating_sub(reach)]);
                row.push(log(around.tokens));
                row.extend(around.means());
            }
            for reach in LIKENESS {
                let alike = &alike[&likeness(at, reach)];
                row.extend([log(alike.blocks), log(alike.tokens)]);
                row.extend(alike.means());
            }
            row.push(log(
                siblings[&elements[&paths[at][0]].siblings].members as f64
            ));
            let innermost = entries[at].first();
            let largest = entries[at]
                .iter()
                .max_by(|a, b| a.1.sum.tokens.total_cmp(&b.1.sum.tokens));
            for entries in [innermost, largest] {
                match entries {
                    Some((distance, siblings)) => row.extend(siblings.features(*distance, &page)),
                    None => row.extend([-1.; 8 + SIGNALS]),
                }
            }
            row.extend(&about);
            row.into_iter().map(|value| value as f32).collect()
        })
        .collect()
}
