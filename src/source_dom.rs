//! The Source DOM as Rendering and Alignment read it: its Blocks, and the
//! page's content in document order.

use std::ops::Range;

use ego_tree::NodeRef;
use ego_tree::iter::Edge;
use scraper::{Html, Node};

use crate::select::semantic;
use crate::text::{Tokenizer, Tokens};

type BlockId = usize;

/// How a Block is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Heading(u8),
    Code,
    Table,
}

pub(crate) struct BlockNode<'a> {
    pub kind: Kind,
    pub node: NodeRef<'a, Node>,
    /// The innermost navigation, aside, footer or hidden element around it.
    pub chrome: Option<ego_tree::NodeId>,
    pub tokens: usize,
}

/// A container that shapes the Markdown of the Blocks in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Container {
    List,
    OrderedList,
    Item,
    Quote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Strong,
    Emphasis,
    Code,
    Strike,
    Link(usize),
}

/// The page's content, flattened into document order.
pub(crate) enum Item<'a> {
    Text(BlockId, &'a str),
    /// A formula as TeX.
    Formula(BlockId, String),
    LineBreak(BlockId),
    Image {
        /// The Block it stands in, if that Block holds text.
        block: Option<BlockId>,
        node: NodeRef<'a, Node>,
    },
    /// A code block or data table, rendered from its node.
    Whole(BlockId),
    /// The edge of a block-level element.
    Boundary,
    Open(Container),
    Close,
    Start(Mark),
    End(Mark),
}

pub(crate) struct Link {
    pub href: String,
    /// The Blocks with text inside the link, in document order.
    pub blocks: Vec<BlockId>,
    /// A `#` or `¶` that links a heading to itself.
    pub is_anchor_mark: bool,
}

/// Consecutive tokens of one Block.
pub(crate) struct Fragment {
    pub block: BlockId,
    pub tokens: Range<usize>,
}

pub(crate) struct SourceDom<'a> {
    pub blocks: Vec<BlockNode<'a>>,
    pub items: Vec<Item<'a>>,
    pub links: Vec<Link>,
    pub tokens: Tokens,
    pub fragments: Vec<Fragment>,
}

/// Parse repaired HTML, without the elements that are never content.
pub(crate) fn parse(html: &str) -> Html {
    let mut doc = Html::parse_document(html);
    let dead: Vec<_> = doc
        .tree
        .nodes()
        .filter(|node| {
            element(node).is_some_and(|name| matches!(name, "script" | "style" | "noscript"))
        })
        .map(|node| node.id())
        .collect();
    for id in dead {
        if let Some(mut node) = doc.tree.get_mut(id) {
            node.detach();
        }
    }
    doc
}

pub(crate) fn element<'a>(node: &NodeRef<'a, Node>) -> Option<&'a str> {
    node.value().as_element().map(|element| element.name())
}

pub(crate) fn attribute<'a>(node: &NodeRef<'a, Node>, name: &str) -> Option<&'a str> {
    node.value().as_element()?.attr(name)
}

/// Elements whose text a reader never sees as text.
pub(crate) fn is_skipped(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "noscript"
            | "svg"
            | "head"
            | "iframe"
            | "object"
            | "audio"
            | "video"
            | "canvas"
            | "textarea"
            | "select"
            | "datalist"
            | "input"
    )
}

fn is_block_level(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "button"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "legend"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

fn heading_level(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'h', level @ b'1'..=b'6'] => Some(level - b'0'),
        _ => None,
    }
}

fn container(name: &str) -> Option<Container> {
    Some(match name {
        "ul" | "menu" => Container::List,
        "ol" => Container::OrderedList,
        "li" => Container::Item,
        "blockquote" => Container::Quote,
        _ => return None,
    })
}

/// Whether a heading holds only its own words. Broken markup wraps whole
/// sections in a heading, and those are not one Block.
fn is_whole_heading(node: &NodeRef<Node>) -> bool {
    !node.descendants().skip(1).any(|inner| {
        element(&inner).is_some_and(|name| {
            heading_level(name).is_some()
                || matches!(name, "p" | "ul" | "ol" | "table" | "pre" | "blockquote")
        })
    })
}

const DATA_CELL_MAX_CHARS: usize = 600;

/// Whether a table holds data rather than laying out the page: rows of short
/// cells, without the structure of a document inside them. Without a label,
/// most rows must fill more than one cell.
fn is_data_table(table: &NodeRef<Node>) -> bool {
    if attribute(table, "role").is_some_and(|role| matches!(role, "presentation" | "none")) {
        return false;
    }
    let (mut rows, mut wide_rows, mut filled_rows, mut labelled) = (0, 0, 0, false);
    let mut has_code = false;
    for node in table.descendants().skip(1) {
        let Some(name) = element(&node) else {
            continue;
        };
        match name {
            "table" | "form" => return false,
            "pre" => has_code = true,
            "th" | "caption" => labelled = true,
            _ => {}
        }
        if name == "tr" {
            rows += 1;
            let cells = || {
                node.children()
                    .filter(|cell| matches!(element(cell), Some("td" | "th")))
            };
            wide_rows += usize::from(cells().count() > 1);
            filled_rows += usize::from(cells().filter(is_filled).count() > 1);
        }
    }
    if wide_rows == 0 || rows < 2 {
        return false;
    }
    // A code viewer lays out one block of code beside its line numbers.
    if has_code && (!labelled || table.descendants().any(|node| is_long(&node, "pre"))) {
        return false;
    }
    if labelled {
        return true;
    }
    filled_rows * 2 > rows
        && !table.descendants().any(|node| match element(&node) {
            Some("td") => is_long(&node, "td"),
            Some(name) => heading_level(name).is_some() || name == "blockquote",
            None => false,
        })
}

fn is_long(node: &NodeRef<Node>, name: &str) -> bool {
    element(node) == Some(name)
        && node
            .descendants()
            .filter_map(|text| text.value().as_text())
            .map(|text| text.trim().chars().count())
            .sum::<usize>()
            > DATA_CELL_MAX_CHARS
}

fn is_filled(cell: &NodeRef<Node>) -> bool {
    cell.descendants().any(|node| match node.value() {
        Node::Text(text) => !text.trim().is_empty(),
        _ => element(&node) == Some("img"),
    })
}

/// The TeX a MathML formula carries as its annotation.
pub(crate) fn annotated_tex(math: &NodeRef<Node>) -> Option<String> {
    let annotation = math.descendants().find(|node| {
        element(node) == Some("annotation")
            && attribute(node, "encoding") == Some("application/x-tex")
    })?;
    let tex: String = annotation
        .descendants()
        .filter_map(|node| node.value().as_text())
        .map(|text| &**text)
        .collect();
    let tex = tex.split_whitespace().collect::<Vec<_>>().join(" ");
    let tex = tex
        .strip_prefix(r"{\displaystyle ")
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(&tex);
    (!tex.is_empty()).then(|| tex.to_string())
}

struct Builder<'a> {
    dom: SourceDom<'a>,
    tokenizer: Tokenizer,
    /// The Block of the word being read.
    token_block: Option<BlockId>,
    /// Block-level elements around the current node, with the Block each one
    /// turned into once it held text.
    around: Vec<(NodeRef<'a, Node>, Option<BlockId>)>,
    chrome: Vec<ego_tree::NodeId>,
    links: Vec<usize>,
    heading: Option<ego_tree::NodeId>,
}

impl<'a> SourceDom<'a> {
    pub fn new(doc: &'a Html) -> Self {
        let mut builder = Builder {
            dom: SourceDom {
                blocks: Vec::new(),
                items: Vec::new(),
                links: Vec::new(),
                tokens: Tokens::default(),
                fragments: Vec::new(),
            },
            tokenizer: Tokenizer::default(),
            token_block: None,
            around: Vec::new(),
            chrome: Vec::new(),
            links: Vec::new(),
            heading: None,
        };
        let mut skipping = None;
        for edge in doc.tree.root().traverse() {
            match edge {
                Edge::Open(node) if skipping.is_none() => {
                    if !builder.open(node) {
                        skipping = Some(node.id());
                    }
                }
                Edge::Close(node) => {
                    if skipping.is_none() {
                        builder.close(node);
                    } else if skipping == Some(node.id()) {
                        skipping = None;
                    }
                }
                Edge::Open(_) => {}
            }
        }
        builder.end_word();
        builder.dom.tokens = builder.tokenizer.finish();
        builder.dom
    }

    /// The words of one Block of text.
    pub fn text(&self, block: BlockId) -> String {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Text(of, piece) if *of == block => Some(*piece),
                Item::LineBreak(of) if *of == block => Some(" "),
                _ => None,
            })
            .collect()
    }

    /// The words of each kept Block, on one line except in code.
    pub fn texts(&self, kept: &[bool]) -> Vec<(BlockId, String)> {
        let mut texts = vec![String::new(); self.blocks.len()];
        for item in &self.items {
            match item {
                Item::Text(block, piece) if kept[*block] => texts[*block].push_str(piece),
                Item::Formula(block, tex) if kept[*block] => texts[*block].push_str(tex),
                Item::LineBreak(block) if kept[*block] => texts[*block].push(' '),
                Item::Whole(block) if kept[*block] => {
                    texts[*block] = match self.blocks[*block].kind {
                        Kind::Code => code_text(&self.blocks[*block].node),
                        _ => joined_text(&self.blocks[*block].node),
                    }
                }
                _ => {}
            }
        }
        texts
            .into_iter()
            .enumerate()
            .filter(|(block, _)| kept[*block])
            .map(|(block, text)| match self.blocks[block].kind {
                Kind::Code => (block, text),
                _ => (block, text.split_whitespace().collect::<Vec<_>>().join(" ")),
            })
            .collect()
    }
}

fn joined_text(node: &NodeRef<Node>) -> String {
    node.descendants()
        .filter_map(|text| text.value().as_text())
        .map(|text| &**text)
        .collect::<Vec<_>>()
        .join(" ")
}

impl<'a> Builder<'a> {
    /// Take in a node. Returns whether to read its children.
    fn open(&mut self, node: NodeRef<'a, Node>) -> bool {
        if let Node::Text(text) = node.value() {
            self.text(text);
            return false;
        }
        let Some(name) = element(&node) else {
            return !matches!(node.value(), Node::Comment(_));
        };
        if is_skipped(name) {
            return false;
        }
        if self.current_block().is_some() && stands_apart(&node, name) {
            self.text(" ");
        }
        if semantic::is_chrome(node.value().as_element().expect("has a name")) {
            self.chrome.push(node.id());
        }
        match name {
            "br" => {
                self.end_word();
                if let Some(block) = self.current_block() {
                    self.dom.items.push(Item::LineBreak(block));
                }
                return false;
            }
            "img" => {
                let block = self.current_block();
                self.dom.items.push(Item::Image { block, node });
                return false;
            }
            "math" => {
                if let Some(tex) = annotated_tex(&node) {
                    self.end_word();
                    let block = self.block();
                    self.dom.items.push(Item::Formula(block, tex));
                    return false;
                }
            }
            "a" => {
                let href = attribute(&node, "href").unwrap_or("").trim();
                let link = self.dom.links.len();
                self.dom.links.push(Link {
                    href: href.to_string(),
                    blocks: Vec::new(),
                    is_anchor_mark: href.starts_with('#') && !has_words(&node),
                });
                self.links.push(link);
                self.dom.items.push(Item::Start(Mark::Link(link)));
            }
            _ => {}
        }
        if let Some(mark) = mark(name) {
            self.dom.items.push(Item::Start(mark));
        }
        // A heading's layout elements and buttons are part of its line.
        if self.heading.is_some() || !is_block_level(name) {
            return true;
        }
        self.end_word();
        self.dom.items.push(Item::Boundary);
        if name == "pre" || (name == "table" && is_data_table(&node)) {
            self.whole(
                node,
                if name == "pre" {
                    Kind::Code
                } else {
                    Kind::Table
                },
            );
            if self.chrome.last() == Some(&node.id()) {
                self.chrome.pop();
            }
            return false;
        }
        if heading_level(name).is_some() && is_whole_heading(&node) {
            self.heading = Some(node.id());
        }
        if let Some(container) = container(name) {
            self.dom.items.push(Item::Open(container));
        }
        self.around.push((node, None));
        true
    }

    fn close(&mut self, node: NodeRef<'a, Node>) {
        let Some(name) = element(&node) else {
            return;
        };
        if self.chrome.last() == Some(&node.id()) {
            self.chrome.pop();
        }
        if name == "a"
            && let Some(link) = self.links.pop()
        {
            self.dom.items.push(Item::End(Mark::Link(link)));
        }
        if let Some(mark) = mark(name) {
            self.dom.items.push(Item::End(mark));
        }
        if self
            .around
            .last()
            .is_none_or(|(block, _)| block.id() != node.id())
        {
            return;
        }
        self.end_word();
        self.around.pop();
        self.heading = None;
        if container(name).is_some() {
            self.dom.items.push(Item::Close);
        }
        self.dom.items.push(Item::Boundary);
    }

    fn text(&mut self, text: &'a str) {
        let blank = text.trim().is_empty();
        let block = match self.current_block() {
            Some(block) => block,
            // White space does not make a Block, but separates words.
            None if blank => {
                self.end_word();
                return;
            }
            None => self.block(),
        };
        if !blank {
            for link in &self.links {
                let blocks = &mut self.dom.links[*link].blocks;
                if blocks.last() != Some(&block) {
                    blocks.push(block);
                }
            }
        }
        self.feed(block, text);
        self.dom.items.push(Item::Text(block, text));
    }

    /// A code block or data table: one Block, whatever is inside.
    fn whole(&mut self, node: NodeRef<'a, Node>, kind: Kind) {
        let block = self.add_block(node, kind);
        let mut skipping = None;
        for edge in node.traverse() {
            if let Some(id) = skipping {
                if matches!(edge, Edge::Close(inner) if inner.id() == id) {
                    skipping = None;
                }
                continue;
            }
            match edge {
                // It repeats the formula it belongs to.
                Edge::Open(inner) if element(&inner) == Some("annotation") => {
                    skipping = Some(inner.id());
                }
                Edge::Open(inner) => match inner.value() {
                    Node::Text(text) => self.feed(block, text),
                    _ if element(&inner)
                        .is_some_and(|name| name == "br" || is_block_level(name)) =>
                    {
                        self.end_word();
                    }
                    _ => {}
                },
                Edge::Close(inner) if element(&inner).is_some_and(is_block_level) => {
                    self.end_word();
                }
                Edge::Close(_) => {}
            }
        }
        self.end_word();
        for link in &self.links {
            self.dom.links[*link].blocks.push(block);
        }
        self.dom.items.push(Item::Whole(block));
        self.dom.items.push(Item::Boundary);
    }

    fn feed(&mut self, block: BlockId, text: &str) {
        if self.token_block != Some(block) {
            self.end_word();
            self.token_block = Some(block);
        }
        self.tokenizer.feed(text);
        self.claim_tokens();
    }

    fn end_word(&mut self) {
        self.tokenizer.end_word();
        self.claim_tokens();
    }

    /// Give the tokens read since the last call to the Block they came from.
    fn claim_tokens(&mut self) {
        let end = self.tokenizer.count();
        let start = self.dom.fragments.last().map_or(0, |last| last.tokens.end);
        let Some(block) = self.token_block.filter(|_| start < end) else {
            return;
        };
        self.dom.blocks[block].tokens += end - start;
        match self.dom.fragments.last_mut() {
            Some(last) if last.block == block => last.tokens.end = end,
            _ => self.dom.fragments.push(Fragment {
                block,
                tokens: start..end,
            }),
        }
    }

    fn current_block(&self) -> Option<BlockId> {
        self.around.last()?.1
    }

    /// The Block of the innermost block-level element, made on first use.
    fn block(&mut self) -> BlockId {
        let (node, block) = *self.around.last().expect("text is inside <html>");
        if let Some(block) = block {
            return block;
        }
        let kind = match element(&node).and_then(heading_level) {
            Some(level) if self.heading.is_some() => Kind::Heading(level),
            _ => Kind::Text,
        };
        let block = self.add_block(node, kind);
        self.around.last_mut().expect("read above").1 = Some(block);
        block
    }

    fn add_block(&mut self, node: NodeRef<'a, Node>, kind: Kind) -> BlockId {
        self.dom.blocks.push(BlockNode {
            kind,
            node,
            chrome: self.chrome.last().copied(),
            tokens: 0,
        });
        self.dom.blocks.len() - 1
    }
}

fn mark(name: &str) -> Option<Mark> {
    Some(match name {
        "strong" | "b" => Mark::Strong,
        "em" | "i" => Mark::Emphasis,
        "code" | "kbd" | "samp" | "tt" => Mark::Code,
        "del" | "s" | "strike" => Mark::Strike,
        _ => return None,
    })
}

/// Whether only styling separates an element from the one right before it:
/// links in a row, or a row of like items such as a film's year and length.
/// Pieces of one word are not apart: they share a link, or the second goes on
/// in lower case, or each is a letter of animated text.
fn stands_apart(node: &NodeRef<Node>, name: &str) -> bool {
    let Some(before) = node
        .prev_sibling()
        .filter(|before| element(before) == Some(name))
    else {
        return false;
    };
    let same = |key| attribute(node, key) == attribute(&before, key);
    let (left, right) = (joined_text(&before), joined_text(node));
    let apart = match name {
        "a" => !same("href"),
        "span" => {
            attribute(node, "class").is_some()
                && same("class")
                && !right.starts_with(char::is_lowercase)
                && left.chars().chain(right.chars()).nth(2).is_some()
        }
        _ => false,
    };
    apart && left.ends_with(char::is_alphanumeric) && right.starts_with(char::is_alphanumeric)
}

fn has_words(node: &NodeRef<Node>) -> bool {
    node.descendants()
        .filter_map(|text| text.value().as_text())
        .any(|text| text.chars().any(char::is_alphanumeric))
}

/// A code block's text. Highlighters put each line in an element of its own.
pub(crate) fn code_text(pre: &NodeRef<Node>) -> String {
    let mut text = String::new();
    let mut skipping = None;
    for edge in pre.traverse() {
        match edge {
            Edge::Open(node) if skipping.is_none() => match node.value() {
                Node::Text(piece) => text.push_str(piece),
                Node::Element(inner) if inner.name() == "br" => text.push('\n'),
                Node::Element(inner) if inner.name() == "button" || is_skipped(inner.name()) => {
                    skipping = Some(node.id());
                }
                Node::Element(inner)
                    if inner.name() != "pre"
                        && is_block_level(inner.name())
                        && !text.is_empty()
                        && !text.ends_with('\n') =>
                {
                    text.push('\n');
                }
                _ => {}
            },
            Edge::Close(node) => {
                if skipping == Some(node.id()) {
                    skipping = None;
                } else if skipping.is_none()
                    && element(&node).is_some_and(|name| name != "pre" && is_block_level(name))
                    && !text.ends_with('\n')
                {
                    text.push('\n');
                }
            }
            Edge::Open(_) => {}
        }
    }
    text
}
