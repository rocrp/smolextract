//! Rendering: writes a Selection as Markdown from the Source DOM.
//!
//! The kept Blocks are first written as plain HTML, holding only what Markdown
//! can say: layout elements are gone, links lie inside one Block and tables are
//! regular. The converter then turns that into Markdown.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use ego_tree::iter::Edge;
use ego_tree::{NodeId, NodeRef};
use scraper::Node;
use url::Url;

use crate::markdown;
use crate::source_dom::{
    Container, Item, Kind, Mark, SourceDom, annotated_tex, attribute, code_text, element,
    is_skipped,
};
use crate::text::is_private_use;

/// Stands for `<br>` in a table cell, where Markdown has no line break of its
/// own. Private use characters of the page itself are dropped.
const CELL_BREAK: char = '\u{E000}';
const MAX_SPAN: usize = 50;

regex!(EMPTY_LINK_RE, r#"<a href="[^"]*">\s*</a>"#);

pub(crate) struct Rendered {
    pub markdown: String,
    pub images: usize,
}

/// `images` are the image elements that may be shown, with their alt texts.
pub(crate) fn render(
    dom: &SourceDom,
    kept: &[bool],
    images: &HashMap<NodeId, String>,
    url: &str,
) -> Rendered {
    let mut writer = Writer {
        dom,
        kept,
        base: Url::parse(url).ok(),
        html: String::new(),
        containers: Vec::new(),
        in_block: None,
        marks: Vec::new(),
        open_marks: Vec::new(),
        link_blocks: Vec::new(),
        images,
        written_images: Cell::new(0),
    };
    writer.link_blocks = (0..dom.links.len())
        .map(|link| writer.linked_block(link))
        .collect();
    let shown = shown_images(dom, kept, images);
    for item in &dom.items {
        match item {
            Item::Text(block, text) if kept[*block] => writer.text(*block, text),
            Item::Formula(block, tex) if kept[*block] => {
                writer.inline(Some(*block), |html| push_formula(html, tex));
            }
            Item::LineBreak(block) if kept[*block] => writer.line_break(),
            Item::Image { block, node } if shown.contains(&node.id()) => {
                let image = writer.image(node);
                writer.inline(*block, |html| html.push_str(&image));
            }
            Item::Whole(block) if kept[*block] => writer.whole(*block),
            Item::Boundary => writer.end_block(),
            Item::Open(container) => writer.containers.push((*container, false)),
            Item::Close => writer.close_container(),
            Item::Start(mark) => writer.marks.push(*mark),
            Item::End(mark) => writer.end_mark(*mark),
            _ => {}
        }
    }
    writer.end_block();
    Rendered {
        markdown: markdown::html_to_markdown(&writer.html).replace(CELL_BREAK, "<br>"),
        images: writer.written_images.get(),
    }
}

/// An image follows the Block it is in. One that stands alone follows the text
/// before or after it.
fn shown_images(
    dom: &SourceDom,
    kept: &[bool],
    images: &HashMap<NodeId, String>,
) -> HashSet<NodeId> {
    let mut shown: Vec<(NodeId, bool)> = Vec::new();
    // Images since the last text, waiting for the text after them.
    let mut waiting = 0;
    let mut before = false;
    for item in &dom.items {
        match item {
            Item::Image { block, node } if images.contains_key(&node.id()) => match block {
                Some(block) => shown.push((node.id(), kept[*block])),
                None => {
                    waiting += 1;
                    shown.push((node.id(), before));
                }
            },
            Item::Text(block, _) | Item::Whole(block) if dom.blocks[*block].tokens > 0 => {
                if kept[*block] {
                    let from = shown.len() - waiting;
                    shown[from..].iter_mut().for_each(|image| image.1 = true);
                }
                waiting = 0;
                before = kept[*block];
            }
            _ => {}
        }
    }
    shown
        .into_iter()
        .filter_map(|(image, is_shown)| is_shown.then_some(image))
        .collect()
}

struct Writer<'a, 'd> {
    dom: &'d SourceDom<'a>,
    kept: &'d [bool],
    base: Option<Url>,
    html: String,
    /// Lists, items and quotes around the current place, and whether each is
    /// written yet. One without kept content never is.
    containers: Vec<(Container, bool)>,
    /// The closing tag of the paragraph or heading being written.
    in_block: Option<&'static str>,
    /// Formatting around the current place, and what of it is written.
    marks: Vec<Mark>,
    open_marks: Vec<Mark>,
    /// The one Block each link is written in.
    link_blocks: Vec<Option<usize>>,
    images: &'d HashMap<NodeId, String>,
    written_images: Cell<usize>,
}

const HEADING_TAGS: [(&str, &str); 6] = [
    ("<h1>", "</h1>"),
    ("<h2>", "</h2>"),
    ("<h3>", "</h3>"),
    ("<h4>", "</h4>"),
    ("<h5>", "</h5>"),
    ("<h6>", "</h6>"),
];

impl Writer<'_, '_> {
    /// Where to write a link that wraps several Blocks, as cards do: on their
    /// heading, else on the first.
    fn linked_block(&self, link: usize) -> Option<usize> {
        let mut kept = self.dom.links[link]
            .blocks
            .iter()
            .copied()
            .filter(|block| self.kept[*block] && self.dom.blocks[*block].kind != Kind::Code);
        let first = kept.clone().next()?;
        Some(
            kept.find(|block| matches!(self.dom.blocks[*block].kind, Kind::Heading(_)))
                .unwrap_or(first),
        )
    }

    fn text(&mut self, block: usize, text: &str) {
        if self
            .marks
            .iter()
            .any(|mark| matches!(mark, Mark::Link(link) if self.dom.links[*link].is_anchor_mark))
        {
            return;
        }
        if text.trim().is_empty() {
            // Between Blocks white space means nothing.
            if self.in_block.is_some() {
                self.html.push(' ');
            }
            return;
        }
        self.inline(Some(block), |html| {
            let starts_line = html.ends_with("<br>");
            push_escaped(html, if starts_line { text.trim_start() } else { text });
        });
    }

    fn line_break(&mut self) {
        if self.in_block.is_none() {
            return;
        }
        let one_line = self.in_block.is_some_and(|tag| tag.starts_with("</h"))
            || self
                .open_marks
                .iter()
                .any(|mark| matches!(mark, Mark::Link(_) | Mark::Code));
        self.html.push_str(if one_line { " " } else { "<br>" });
    }

    fn image(&self, node: &NodeRef<Node>) -> String {
        self.written_images.set(self.written_images.get() + 1);
        let mut html = String::from("<img alt=\"");
        push_escaped(&mut html, &self.images[&node.id()]);
        html.push_str("\" src=\"");
        push_escaped(
            &mut html,
            &self.resolve(attribute(node, "src").unwrap_or("")),
        );
        html.push_str("\">");
        html
    }

    /// Write inline content, first opening whatever is due around it.
    fn inline(&mut self, block: Option<usize>, write: impl FnOnce(&mut String)) {
        if self.in_block.is_none() {
            self.open_containers();
            let (open, close) = match block.map(|block| self.dom.blocks[block].kind) {
                Some(Kind::Heading(level)) => HEADING_TAGS[usize::from(level) - 1],
                // An item's first line is its own; a paragraph would spread
                // the list out.
                _ if self.html.ends_with("<li>") => ("", ""),
                _ => ("<p>", "</p>"),
            };
            self.html.push_str(open);
            self.in_block = Some(close);
        }
        self.open_marks(block);
        write(&mut self.html);
    }

    fn open_marks(&mut self, block: Option<usize>) {
        let in_heading = self.in_block.is_some_and(|tag| tag.starts_with("</h"));
        let mut wanted: Vec<Mark> = Vec::new();
        for &mark in &self.marks {
            let applies = match mark {
                // A link without text of its own is around an image.
                Mark::Link(link) => {
                    is_followable(&self.dom.links[link].href)
                        && (self.link_blocks[link] == block
                            || self.dom.links[link].blocks.is_empty())
                }
                Mark::Strong => !in_heading,
                _ => true,
            };
            if applies && !wanted.contains(&mark) {
                wanted.push(mark);
            }
        }
        // Nothing is read as Markdown inside of code, so code goes innermost.
        wanted.sort_by_key(|mark| *mark == Mark::Code);
        let shared = self
            .open_marks
            .iter()
            .zip(&wanted)
            .take_while(|(open, wanted)| open == wanted)
            .count();
        self.close_marks(shared);
        for &mark in &wanted[shared..] {
            match mark {
                Mark::Strong => self.html.push_str("<strong>"),
                Mark::Emphasis => self.html.push_str("<em>"),
                Mark::Code => self.html.push_str("<code>"),
                Mark::Strike => self.html.push_str("<del>"),
                Mark::Link(link) => {
                    let target = self.resolve(&self.dom.links[link].href);
                    self.html.push_str("<a href=\"");
                    push_escaped(&mut self.html, &target);
                    self.html.push_str("\">");
                }
            }
            self.open_marks.push(mark);
        }
    }

    fn close_marks(&mut self, keep: usize) {
        while self.open_marks.len() > keep {
            let mark = self.open_marks.pop().expect("longer than keep");
            self.html.push_str(match mark {
                Mark::Strong => "</strong>",
                Mark::Emphasis => "</em>",
                Mark::Code => "</code>",
                Mark::Strike => "</del>",
                Mark::Link(_) => "</a>",
            });
        }
    }

    fn end_mark(&mut self, mark: Mark) {
        if let Some(at) = self.marks.iter().rposition(|open| *open == mark) {
            self.marks.remove(at);
        }
        if let Some(at) = self.open_marks.iter().position(|open| *open == mark)
            && !self.marks.contains(&mark)
        {
            self.close_marks(at);
        }
    }

    fn end_block(&mut self) {
        self.close_marks(0);
        if let Some(close) = self.in_block.take() {
            self.html.push_str(close);
        }
    }

    fn open_containers(&mut self) {
        for at in 0..self.containers.len() {
            let (container, written) = self.containers[at];
            if written {
                continue;
            }
            // An item that starts with a list of its own adds only a level.
            let is_bare_item = container == Container::Item
                && matches!(
                    self.containers.get(at + 1),
                    Some((Container::List | Container::OrderedList, false))
                );
            let continues_list = matches!(container, Container::List | Container::OrderedList)
                && at > 0
                && self.containers[at - 1] == (Container::Item, false);
            if is_bare_item || continues_list {
                continue;
            }
            self.html.push_str(match container {
                Container::List => "<ul>",
                Container::OrderedList => "<ol>",
                Container::Item => "<li>",
                Container::Quote => "<blockquote>",
            });
            self.containers[at].1 = true;
        }
    }

    fn close_container(&mut self) {
        self.end_block();
        if let Some((container, true)) = self.containers.pop() {
            self.html.push_str(match container {
                Container::List => "</ul>",
                Container::OrderedList => "</ol>",
                Container::Item => "</li>",
                Container::Quote => "</blockquote>",
            });
        }
    }

    fn whole(&mut self, block: usize) {
        self.end_block();
        self.open_containers();
        let node = self.dom.blocks[block].node;
        match self.dom.blocks[block].kind {
            Kind::Table => self.table(&node),
            _ => self.code(&node),
        }
    }

    fn code(&mut self, pre: &NodeRef<Node>) {
        let text = code_text(pre);
        let class = |node: &NodeRef<Node>| attribute(node, "class").unwrap_or("").to_string();
        let code = pre
            .descendants()
            .find(|node| element(node) == Some("code"))
            .map(|code| class(&code))
            .unwrap_or_default();
        self.html.push_str("<pre class=\"");
        push_escaped(&mut self.html, &class(pre));
        self.html.push_str("\"><code class=\"");
        push_escaped(&mut self.html, &code);
        self.html.push_str("\">");
        push_escaped(&mut self.html, text.trim_matches('\n'));
        self.html.push_str("</code></pre>");
    }

    /// Write a table in the one regular shape the converter reads: a header
    /// row, then rows of as many cells. Without a header of its own the table
    /// gets an empty one, so that its first row stays data.
    fn table(&mut self, table: &NodeRef<Node>) {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut header = None;
        let mut spans: Vec<usize> = Vec::new();
        for row in table
            .descendants()
            .filter(|node| element(node) == Some("tr"))
        {
            let mut cells = Vec::new();
            let mut only_labels = true;
            let pad = |cells: &mut Vec<String>, spans: &mut Vec<usize>| {
                while let Some(left) = spans.get_mut(cells.len()).filter(|left| **left > 0) {
                    *left -= 1;
                    cells.push(String::new());
                }
            };
            for cell in row.children() {
                let Some(name @ ("td" | "th")) = element(&cell) else {
                    continue;
                };
                pad(&mut cells, &mut spans);
                only_labels &= name == "th";
                let span = |name| {
                    attribute(&cell, name)
                        .and_then(|span| span.trim().parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_SPAN)
                };
                let (columns, below) = (span("colspan"), span("rowspan") - 1);
                let mut content = self.cell(&cell);
                for _ in 0..columns {
                    if spans.len() <= cells.len() {
                        spans.resize(cells.len() + 1, 0);
                    }
                    spans[cells.len()] = below;
                    cells.push(std::mem::take(&mut content));
                }
            }
            pad(&mut cells, &mut spans);
            if cells.iter().all(String::is_empty) {
                continue;
            }
            let in_head = row
                .parent()
                .is_some_and(|parent| element(&parent) == Some("thead"));
            if rows.is_empty() && header.is_none() && (in_head || only_labels) {
                header = Some(cells);
            } else {
                rows.push(cells);
            }
        }
        if let Some(caption) = table
            .descendants()
            .find(|node| element(node) == Some("caption"))
        {
            let caption = self.cell(&caption);
            if !caption.is_empty() {
                let _ = write!(self.html, "<p>{caption}</p>");
            }
        }
        let mut header = header.unwrap_or_default();
        // A `rowspan` or `colspan` can reach past the last column.
        let filled = |row: &Vec<String>| row.iter().rposition(|cell| !cell.is_empty());
        let width = rows
            .iter()
            .chain([&header])
            .filter_map(filled)
            .max()
            .map_or(0, |last| last + 1);
        header.resize(width, String::new());
        self.html.push_str("<table><thead><tr>");
        for cell in &header {
            let _ = write!(self.html, "<th>{cell}</th>");
        }
        self.html.push_str("</tr></thead><tbody>");
        for mut row in rows {
            row.resize(width, String::new());
            self.html.push_str("<tr>");
            for cell in &row {
                let _ = write!(self.html, "<td>{cell}</td>");
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</tbody></table>");
    }

    /// A cell's content on one line.
    fn cell(&self, cell: &NodeRef<Node>) -> String {
        let mut out = String::new();
        let mut skipping: Option<NodeId> = None;
        // Whether a line has ended since the last text.
        let mut broken = false;
        let mut in_code = false;
        for edge in cell.traverse() {
            let (node, opens) = match edge {
                Edge::Open(node) => (node, true),
                Edge::Close(node) => (node, false),
            };
            if let Some(id) = skipping {
                if id == node.id() && !opens {
                    skipping = None;
                }
                continue;
            }
            if let Node::Text(text) = node.value() {
                if !opens {
                    continue;
                }
                if text.trim().is_empty() {
                    out.push(' ');
                    continue;
                }
                if std::mem::take(&mut broken) && has_text(&out) {
                    out.push(CELL_BREAK);
                }
                push_escaped(&mut out, text);
                continue;
            }
            let Some(name) = element(&node) else {
                continue;
            };
            if opens && (is_skipped(name) || name == "button") {
                skipping = Some(node.id());
                continue;
            }
            match name {
                "br" if opens => broken = true,
                "img" if opens && self.images.contains_key(&node.id()) => {
                    out.push_str(&self.image(&node));
                }
                "p" | "div" | "li" | "ul" | "ol" | "dt" | "dd" | "h1" | "h2" | "h3" | "h4"
                | "h5" | "h6" => broken = true,
                "pre" if opens => {
                    skipping = Some(node.id());
                    for line in code_text(&node).lines().filter(|line| has_text(line)) {
                        if has_text(&out) {
                            out.push(CELL_BREAK);
                        }
                        out.push_str("<code>");
                        push_escaped(&mut out, line);
                        out.push_str("</code>");
                    }
                    broken = true;
                }
                "math" if opens && let Some(tex) = annotated_tex(&node) => {
                    skipping = Some(node.id());
                    push_formula(&mut out, &tex);
                }
                "code" | "strong" | "b" | "em" | "i" | "del" | "s" => {
                    in_code = if name == "code" { opens } else { in_code };
                    if opens && std::mem::take(&mut broken) && has_text(&out) {
                        out.push(CELL_BREAK);
                    }
                    let _ = write!(out, "<{}{name}>", if opens { "" } else { "/" });
                }
                "a" => {
                    let href = attribute(&node, "href").unwrap_or("").trim();
                    if !is_followable(href) {
                        continue;
                    }
                    if opens {
                        if std::mem::take(&mut broken) && has_text(&out) {
                            out.push(CELL_BREAK);
                        }
                        out.push_str(if in_code {
                            "</code><a href=\""
                        } else {
                            "<a href=\""
                        });
                        push_escaped(&mut out, &self.resolve(href));
                        out.push_str(if in_code { "\"><code>" } else { "\">" });
                    } else {
                        out.push_str(if in_code { "</code></a><code>" } else { "</a>" });
                    }
                }
                _ => {}
            }
        }
        let out = out.replace("<code></code>", "");
        EMPTY_LINK_RE.replace_all(&out, "").trim().to_string()
    }

    fn resolve(&self, target: &str) -> String {
        let target = target.trim();
        let is_absolute = ["http://", "https://", "//", "#", "mailto:", "tel:"]
            .iter()
            .any(|prefix| target.starts_with(prefix));
        match &self.base {
            Some(base) if !is_absolute => base
                .join(target)
                .map_or_else(|_| target.to_string(), String::from),
            _ => target.to_string(),
        }
    }
}

fn has_text(html: &str) -> bool {
    !html.trim().is_empty()
}

/// Whether a link leads anywhere outside the page's own scripts.
fn is_followable(href: &str) -> bool {
    let scheme = href.get(..11).unwrap_or(href);
    !href.is_empty() && !scheme.eq_ignore_ascii_case("javascript:")
}

/// A formula reads as code, so that its TeX is left alone. A number is text.
fn push_formula(html: &mut String, tex: &str) {
    let is_number = tex
        .chars()
        .all(|c| matches!(c, '0'..='9' | '.' | ',' | '-' | '+'));
    html.push_str(if is_number { "" } else { "<code>$" });
    push_escaped(html, tex);
    html.push_str(if is_number { "" } else { "$</code>" });
}

fn push_escaped(html: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            _ if is_private_use(character) => {}
            _ => html.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::source_dom::{SourceDom, parse};

    #[test]
    fn a_card_link_is_written_on_its_heading() {
        let doc = parse(
            "<div><a href=\"/fuzzy\"><div><h3>Fuzzy mode</h3>\
             <p>Type a few letters and the page you meant is found.</p></div></a>\
             <a href=\"/text\"><div><h3>Text mode</h3>\
             <p>Convert units and currencies, then send the result on.</p></div></a></div>",
        );
        let dom = SourceDom::new(&doc);
        let everything = vec![true; dom.blocks.len()];

        let cards = super::render(
            &dom,
            &everything,
            &Default::default(),
            "https://example.com/",
        );

        assert_eq!(
            cards.markdown.trim(),
            "### [Fuzzy mode](https://example.com/fuzzy)\n\n\
             Type a few letters and the page you meant is found.\n\n\
             ### [Text mode](https://example.com/text)\n\n\
             Convert units and currencies, then send the result on."
        );
    }
}
