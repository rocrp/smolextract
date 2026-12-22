//! Source-level cleanup before parser-backed extraction.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node};

use crate::text::html_unescape;

const SUBSTANTIAL_NOSCRIPT_TEXT: usize = 200;
const SUBSTANTIAL_BLOCKQUOTE_TAIL_TEXT: usize = 20;
/// Below this much `<p>` text trafilatura admits `<div>`s as paragraph
/// candidates in recall focus (`min_extracted_size` 250 × 3).
const SPARSE_PARAGRAPH_TEXT: usize = 750;

regex!(DIV_RE, r"(?i)<div\b");
regex!(LI_OPEN_RE, r"(?i)<li(?:\s|>)");
regex!(A_OPEN_RE, r"(?i)<a(?:\s|>)");
regex!(IMG_OPEN_RE, r"(?i)<img(?:\s|>)");
regex!(ANCHOR_BLOCK_RE, r"(?is)<a\b[^>]*>.*?</a\s*>");
regex!(IMG_TAG_RE, r"(?is)<img\b[^>]*>");
sel!(SEL_P, "p");
sel!(SEL_DIV, "div");
sel!(SEL_LI, "li");
sel!(SEL_A, "a");
sel!(SEL_IMG, "img");

regex!(
    SPAN_OPEN_RE,
    r#"(?is)<span\b[^>]*?\bclass\s*=\s*["']([^"']*)["'][^>]*>"#
);
regex!(
    ANNOTATION_RE,
    r#"(?is)<annotation\b[^>]*\bencoding\s*=\s*["']application/x-tex["'][^>]*>(.*?)</annotation\s*>"#
);
const MATH_BLOCK: &str = r#"<pre class="language-math">(?P<tex>.*?)</pre>"#;
static MATH_ONLY_HEADING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?is)<h[1-6]\b[^>]*>\s*(?:<(?:div|p|span)\b[^>]*>\s*)*(?P<math>{MATH_BLOCK})\s*(?:</(?:div|p|span)\s*>\s*)*</h[1-6]\s*>"
    ))
    .unwrap()
});
/// What a mis-split `$$` block strands between the formula and its tail:
/// the wrappers it closes on the way out, and the empty elements its stray
/// delimiters were parsed into.
const MATH_GAP: &str = r"(?:\s*(?:</[a-z0-9]+\s*>|<(?:blockquote|div|p|span)\b[^>]*>\s*</(?:blockquote|div|p|span)\s*>))*";
/// Only repair a complete paragraph in the captured broken-renderer shape.
/// Unknown markup or a missing closing tag leaves it untouched: a prefix of
/// an ordinary paragraph can also be a substring of the preceding formula.
const INLINE_RUN: &str =
    r"(?:[^<]|<br\s*/?>|</?(?:code|span|em|strong|b|i|u|s|sub|sup|small|mark)\b[^>]*>)*";
static MATH_WITH_TAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?is)(?P<math>{MATH_BLOCK}{MATH_GAP})\s*<p\b[^>]*>(?P<tail>{INLINE_RUN})</p\s*>"
    ))
    .unwrap()
});
// A `<code>` that touches the rendering — on a notation reference, the very
// source the formula was rendered from.
regex!(CODE_AHEAD_RE, r"(?is)\A<code\b[^>]*>([^<]*)</code>");
regex!(CODE_BEHIND_RE, r"(?is)<code\b[^>]*>([^<]*)</code>\z");
regex!(NOSCRIPT_RE, r"(?is)<noscript\b[^>]*>(.*?)</noscript>");
regex!(SCRIPT_RE, r"(?is)<script\b[^>]*>.*?</script>");
regex!(STYLE_RE, r"(?is)<style\b[^>]*>.*?</style>");
regex!(TEMPLATE_RE, r"(?is)<template\b[^>]*>(.*?)</template\s*>");
regex!(TAG_RE, r"(?is)<[^>]+>");
static BLOCKQUOTE_TAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)</blockquote>(.*?)(?:<br\s*/?>\s*<br\s*/?>|<(?:address|article|aside|blockquote|div|footer|form|h[1-6]|header|hr|main|nav|ol|p|pre|section|table|ul)\b|$)",
    )
    .unwrap()
});

/// The generic repairs that turn a fetched page into the Source DOM's markup.
/// They hold for any site and do not depend on what is selected.
pub(crate) fn repair(html: &str) -> Cow<'_, str> {
    [
        drop_data_templates,
        drop_hidden_overlays,
        paragraphize_admonition_headings,
        collapse_katex,
        wrap_orphan_list_items,
        unwrap_image_lightboxes,
    ]
    .into_iter()
    .fold(rescue_noscript(html), |html, step| match step(&html) {
        Cow::Borrowed(_) => html,
        Cow::Owned(repaired) => Cow::Owned(repaired),
    })
}

/// Rescue crawler markup hidden inside `<noscript>`.
///
/// html5ever parses noscript children as raw text when scripting is enabled,
/// which turns crawler HTML into one escaped blob downstream. Substantial
/// noscript payloads are usually real fallback content, so unwrap them before
/// extraction. Tiny payloads are warnings, CSS, tracking pixels, or GTM iframes;
/// dropping them preserves sparse JS-gated pages for browser fallback.
pub(crate) fn rescue_noscript(html: &str) -> Cow<'_, str> {
    if !NOSCRIPT_RE.is_match(html) {
        return Cow::Borrowed(html);
    }

    Cow::Owned(
        NOSCRIPT_RE
            .replace_all(html, |caps: &regex::Captures| {
                let inner = caps.get(1).map_or("", |m| m.as_str());
                if visible_text_len(inner) >= SUBSTANTIAL_NOSCRIPT_TEXT {
                    inner.to_string()
                } else {
                    String::new()
                }
            })
            .into_owned(),
    )
}

/// Drop `<template>` elements that hold a data payload rather than markup.
///
/// A template is inert — never rendered — and one whose body is a JSON
/// document is a store for scripts, not a fragment of the page: Mintlify keeps
/// its whole site manifest, an escaped `{"docsConfig":…}` blob, in one, and
/// extractors read it as the article. Templates holding markup stay: DingTalk
/// ships its visible chrome in one that scripts stamp out.
pub(crate) fn drop_data_templates(html: &str) -> Cow<'_, str> {
    TEMPLATE_RE.replace_all(html, |caps: &regex::Captures| {
        if caps[1].trim_start().starts_with(['{', '[']) {
            String::new()
        } else {
            caps[0].to_string()
        }
    })
}

regex!(
    MDBOOK_CHROME_OPEN_RE,
    r#"(?i)<div\b[^>]*\bid\s*=\s*["'](?:mdbook-help-container|mdbook-menu-bar)["'][^>]*>"#
);

/// Drop mdBook's CSS-hidden overlays (`#mdbook-help-container`, `#mdbook-menu-bar`),
/// which otherwise outrank or pollute short `<main>` chapter index pages.
pub(crate) fn drop_hidden_overlays(html: &str) -> Cow<'_, str> {
    if !MDBOOK_CHROME_OPEN_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    let mut current = html.to_string();
    while let Some(open) = MDBOOK_CHROME_OPEN_RE.find(&current) {
        let Some(end) = element_end(&current, "div", open.start()) else {
            break;
        };
        current.replace_range(open.start()..end, "");
    }
    Cow::Owned(current)
}

regex!(
    ADMONITION_HEADING_RE,
    r#"(?is)<div\b[^>]*\badmonitionHeading[^>]*>(.*?)</div\s*>"#
);
// An `<svg>`, with the `<span>` that holds nothing else: the crate would
// remove an emptied one together with the text after it.
regex!(
    ICON_RE,
    r"(?is)<span\b[^>]*>\s*<svg\b.*?</svg\s*>\s*</span\s*>|<svg\b.*?</svg\s*>"
);

/// Make a Docusaurus admonition's title a paragraph. It is bare text in a
/// `<div>`, which extractors read as chrome, and it can hold the warning
/// itself: "The backlight pin has changed."
pub(crate) fn paragraphize_admonition_headings(html: &str) -> Cow<'_, str> {
    ADMONITION_HEADING_RE.replace_all(html, |caps: &regex::Captures| {
        let title = ICON_RE.replace_all(&caps[1], "");
        format!("<p><strong>{}</strong></p>", title.trim())
    })
}

/// Tags that pass through trafilatura as text inside a list or quote.
const LIST_TAGS: [&str; 6] = ["p", "strong", "b", "em", "i", "code"];
const LIST_TAG_OPEN: u32 = 0xE010;
const LIST_TAG_CLOSE: u32 = 0xE020;
/// A space, and the absence of one, beside a link.
const LINK_SPACE: char = '\u{E003}';
const LINK_JOIN: char = '\u{E004}';

regex!(
    LIST_TOKEN_RE,
    r"(?is)<!--.*?-->|<script\b.*?</script\s*>|<style\b.*?</style\s*>|<pre\b.*?</pre\s*>|<table\b.*?</table\s*>|(?P<icon><svg\b.*?</svg\s*>)|<(?P<close>/?)(?P<tag>[a-z][a-z0-9]*)\b[^>]*>"
);
regex!(EMPTY_SPAN_RE, r"(?i)<span\b[^<>]*>\s*\z");
regex!(LINK_SPACE_RE, r"[\s\x{E003}]*\x{E003}[\s\x{E003}]*");
// A paragraph the crate closed before its first link. U+E010 and U+E020 are
// the markers of `<p>` and `</p>`.
regex!(SPLIT_PARAGRAPH_RE, r"<p>\s*\x{E010}([^<]*)</p>");
regex!(PARAGRAPH_START_RE, r"<p>\s*\x{E010}");
regex!(PARAGRAPH_END_RE, r"\x{E020}\s*</p>");
regex!(LINK_JOIN_RE, r" ?\x{E004}");

fn list_tag_marker(tag: &str, closing: bool) -> Option<char> {
    let index = LIST_TAGS.iter().position(|known| *known == tag)?;
    let base = if closing {
        LIST_TAG_CLOSE
    } else {
        LIST_TAG_OPEN
    };
    char::from_u32(base + index as u32)
}

/// Replace formatting tags inside lists and quotes with plain-text markers,
/// and mark whether a space stands beside each link.
///
/// trafilatura (0.6.1, `process_nested_element`) writes a list item's
/// descendants one after another, each as its text and then its trimmed tail.
/// A link inside `<strong>` therefore lands after the words that follow it
/// ("refer to the . The tutorial …[Working with ESP-IDF]"), and spaces beside
/// inline elements vanish. With only links left as elements there is no
/// nesting to misplace. [`restore_list_markup`] turns the markers back.
pub(crate) fn mark_list_markup(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut depth = 0_usize;
    let mut in_marked_paragraph = false;
    let mut after_icon = false;
    let mut last = 0;
    for caps in LIST_TOKEN_RE.captures_iter(html) {
        let token = caps.get(0).expect("group 0 always participates");
        out.push_str(&html[last..token.start()]);
        last = token.end();
        let closing = caps.name("close").is_some_and(|m| !m.is_empty());
        let tag = caps
            .name("tag")
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        // The crate removes an icon's emptied `<span>` with the text after it.
        if depth > 0 && caps.name("icon").is_some() {
            after_icon = true;
            continue;
        }
        after_icon &= closing && tag == "span";
        if after_icon && let Some(empty) = EMPTY_SPAN_RE.find(&out) {
            out.truncate(empty.start());
            continue;
        }
        match tag.as_str() {
            "ul" | "ol" | "dl" | "blockquote" => {
                depth = if closing {
                    depth.saturating_sub(1)
                } else {
                    depth + 1
                };
                out.push_str(token.as_str());
            }
            "a" if depth > 0 && closing => {
                out.push_str(token.as_str());
                let rest = &html[last..];
                if continues_the_line(rest) {
                    out.push(if rest.starts_with(char::is_whitespace) {
                        LINK_SPACE
                    } else {
                        LINK_JOIN
                    });
                }
            }
            "a" if depth > 0 => {
                if out.ends_with(char::is_whitespace) && !out.trim_end().ends_with('>') {
                    out.push(LINK_SPACE);
                }
                out.push_str(token.as_str());
            }
            _ => match list_tag_marker(&tag, closing) {
                // The crate finds the article by its `<p>` elements, so they
                // stay; the marker inside shows where a paragraph that can be
                // split really ends.
                Some(marker) if depth > 0 && tag == "p" => {
                    if closing && in_marked_paragraph {
                        out.push(marker);
                    }
                    out.push_str(token.as_str());
                    in_marked_paragraph = !closing && holds_inline_markup(&html[last..]);
                    if in_marked_paragraph {
                        out.push(marker);
                    }
                }
                Some(marker) if depth > 0 => out.push(marker),
                _ => out.push_str(token.as_str()),
            },
        }
    }
    out.push_str(&html[last..]);
    out
}

/// Whether the paragraph `rest` continues holds a link or formatting.
fn holds_inline_markup(rest: &str) -> bool {
    LIST_TOKEN_RE
        .captures_iter(rest)
        .filter_map(|caps| caps.name("tag"))
        .map(|tag| tag.as_str().to_ascii_lowercase())
        .find(|tag| !matches!(tag.as_str(), "span" | "br" | "img"))
        .is_some_and(|tag| tag == "a" || (tag != "p" && list_tag_marker(&tag, false).is_some()))
}

/// Whether text, a link or marked formatting comes next, rather than the end
/// of the block.
fn continues_the_line(rest: &str) -> bool {
    let rest = rest.trim_start();
    match LIST_TOKEN_RE.captures(rest) {
        Some(caps) if caps.get(0).is_some_and(|m| m.start() == 0) => {
            caps.name("tag").is_some_and(|tag| {
                let tag = tag.as_str().to_ascii_lowercase();
                tag == "a" || (tag != "p" && list_tag_marker(&tag, false).is_some())
            })
        }
        _ => !rest.is_empty(),
    }
}

/// Turn the markers of [`mark_list_markup`] back into markup.
pub(crate) fn restore_list_markup(html: &str) -> String {
    let html = SPLIT_PARAGRAPH_RE.replace_all(html, "\u{E010}$1");
    let html = PARAGRAPH_START_RE.replace_all(&html, "\u{E010}");
    let html = PARAGRAPH_END_RE.replace_all(&html, "\u{E020}");
    replace_list_markers(&html, |tag, closing| {
        format!("<{}{tag}>", if closing { "/" } else { "" })
    })
}

/// Remove the markers of [`mark_list_markup`] and [`mark_cell_links`] from text
/// that is not markup.
pub(crate) fn drop_markers(text: &str) -> String {
    drop_cell_link_markers(&replace_list_markers(text, |_, _| String::new()))
}

/// Remove the markers from what the crate read about the page.
pub(crate) fn drop_metadata_markers(metadata: &mut trafilatura::Metadata) {
    for text in [
        &mut metadata.title,
        &mut metadata.author,
        &mut metadata.description,
        &mut metadata.sitename,
    ]
    .into_iter()
    .chain(&mut metadata.categories)
    .chain(&mut metadata.tags)
    {
        *text = drop_markers(text);
    }
}

fn replace_list_markers(text: &str, render: impl Fn(&str, bool) -> String) -> String {
    let text = LINK_SPACE_RE.replace_all(text, " ");
    let text = LINK_JOIN_RE.replace_all(&text, "");
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        let code = u32::from(character);
        let tag = |base: u32| {
            code.checked_sub(base)
                .and_then(|index| LIST_TAGS.get(index as usize))
        };
        if let Some(tag) = tag(LIST_TAG_OPEN) {
            out.push_str(&render(tag, false));
        } else if let Some(tag) = tag(LIST_TAG_CLOSE) {
            out.push_str(&render(tag, true));
        } else {
            out.push(character);
        }
    }
    out
}

regex!(LINK_CELL_RE, r"(?is)(<t[dh]\b[^>]*>)(.*?)(</t[dh]\s*>)");
regex!(
    CELL_BLOCK_RE,
    r"(?i)<(?:p|div|ul|ol|dl|table|pre|blockquote|h[1-6])\b"
);
regex!(
    CELL_LINK_RE,
    r#"(?is)<a\s[^>]*?\bhref\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))[^>]*>(.*?)</a\s*>"#
);
regex!(
    CELL_LINK_MARK_RE,
    r"(?s)(<a>\s*)?\x{E005}([\x{E030}-\x{E039}]+)([^\x{E005}\x{E006}]*)\x{E006}(\s*</a>)?"
);
const CELL_LINK_OPEN: char = '\u{E005}';
const CELL_LINK_CLOSE: char = '\u{E006}';
const CELL_LINK_DIGIT: u32 = 0xE030;

/// Carry the links of table cells through trafilatura as text, returning their
/// targets for [`restore_cell_links`].
///
/// In a cell trafilatura (0.6.1, `build_cell_content`) drops a link's target
/// and the text after it: `See <a>Resources</a> now` came out as
/// `See Resources`. A cell that is only a link loses no text, and stays an
/// element so that the crate can still tell a menu from a table.
pub(crate) fn mark_cell_links(html: &str, url: &str) -> (String, Vec<String>) {
    let base = url::Url::parse(url).ok();
    let mut targets = Vec::new();
    let marked = LINK_CELL_RE.replace_all(html, |caps: &regex::Captures| {
        let cell = &caps[2];
        if CELL_BLOCK_RE.is_match(cell) || !CELL_LINK_RE.is_match(cell) {
            return caps[0].to_string();
        }
        let mixed = visible_text_len(&CELL_LINK_RE.replace_all(cell, "")) > 0;
        let content = CELL_LINK_RE.replace_all(cell, |link: &regex::Captures| {
            let href = (1..=3)
                .find_map(|group| link.get(group))
                .map_or("", |m| m.as_str());
            let index: String = targets
                .len()
                .to_string()
                .bytes()
                .filter_map(|digit| char::from_u32(CELL_LINK_DIGIT + u32::from(digit - b'0')))
                .collect();
            targets.push(match &base {
                Some(base) => base
                    .join(&href.replace("&amp;", "&"))
                    .map_or_else(|_| href.to_string(), String::from),
                None => href.to_string(),
            });
            let text = format!("{CELL_LINK_OPEN}{index}{}{CELL_LINK_CLOSE}", &link[4]);
            if mixed {
                text
            } else {
                format!("<a>{text}</a>")
            }
        });
        format!("{}{content}{}", &caps[1], &caps[3])
    });
    (marked.into_owned(), targets)
}

/// Turn the markers of [`mark_cell_links`] back into links.
pub(crate) fn restore_cell_links(html: &str, targets: &[String]) -> String {
    let html = CELL_LINK_MARK_RE.replace_all(html, |caps: &regex::Captures| {
        let index: String = caps[2]
            .chars()
            .filter_map(|digit| char::from_digit(u32::from(digit) - CELL_LINK_DIGIT, 10))
            .collect();
        match index.parse::<usize>().ok().and_then(|i| targets.get(i)) {
            Some(target) => format!(
                r#"<a href="{}">{}</a>"#,
                target.replace('&', "&amp;").replace('"', "&quot;"),
                &caps[3]
            ),
            None => caps[3].to_string(),
        }
    });
    drop_cell_link_markers(&html)
}

/// Remove what is left of a marked link the crate cut in two.
fn drop_cell_link_markers(text: &str) -> String {
    text.replace(
        |c: char| matches!(c, '\u{E005}' | '\u{E006}' | '\u{E030}'..='\u{E039}'),
        "",
    )
}

/// Put every KaTeX rendering back to the TeX it was rendered from.
///
/// KaTeX writes each formula three times: MathML for screen readers, a tree of
/// per-glyph `<span>`s for sighted readers, and the original TeX in an
/// `<annotation>`. An extractor reading the glyph spans gets the formula
/// smeared across dozens of elements — subscripts orphaned, operators
/// repeated — and the Markdown converter then escapes the backslashes of
/// whatever survives. The annotation is the formula stated once, exactly, so
/// it replaces the rendering: a `math` code block for display math, inline
/// code for the rest, both shapes the converter passes through untouched.
pub(crate) fn collapse_katex(html: &str) -> Cow<'_, str> {
    if !html.contains("katex") {
        return Cow::Borrowed(html);
    }
    let mut out = String::with_capacity(html.len());
    let mut consumed = 0;
    for open in SPAN_OPEN_RE.captures_iter(html) {
        let span = open.get(0).expect("regex match always has group 0");
        if span.start() < consumed {
            continue;
        }
        let classes = open.get(1).map_or("", |m| m.as_str());
        let display = has_class(classes, "katex-display");
        if !display && !has_class(classes, "katex") {
            continue;
        }
        let Some(end) = element_end(html, "span", span.start()) else {
            continue;
        };
        let Some(tex) = annotated_tex(&html[span.start()..end]) else {
            continue;
        };
        out.push_str(&html[consumed..span.start()]);
        consumed = end;
        if source_shown_beside(&out, &html[end..], &tex) {
            continue;
        }
        let inline = escape_text(&tex.replace('\n', " "));
        out.push_str(&if !is_tex(&tex) {
            inline
        } else if display {
            format!(r#"<pre class="language-math">{}</pre>"#, escape_text(&tex))
        } else {
            format!("<code>${inline}$</code>")
        });
    }
    if consumed == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[consumed..]);
    Cow::Owned(drop_math_debris(&out))
}

/// Clear away what a renderer that mis-split a `$$` block leaves around the
/// formula it did render.
///
/// Two shapes, both from the same accident. A heading wrapped around display
/// math is one: the block belongs to the article, not to the heading, and
/// trafilatura answers the invalid nesting by emitting the formula twice. A
/// paragraph restating part of the formula as literal TeX is the other — the
/// tail the renderer never fed to KaTeX, which would otherwise read as a
/// second, broken formula beside the real one.
fn drop_math_debris(html: &str) -> String {
    let unwrapped = MATH_ONLY_HEADING_RE.replace_all(html, "$math");
    MATH_WITH_TAIL_RE
        .replace_all(&unwrapped, |caps: &regex::Captures| {
            // A duplicated suffix alone is ambiguous (a following paragraph
            // may explain a variable). Require the stranded display delimiter
            // as evidence that this is broken renderer output.
            let text = visible_text(&caps["tail"]);
            let Some(tail) = text.trim().strip_suffix("$$") else {
                return caps[0].to_string();
            };
            let tail = tex_key(tail);
            if !tail.is_empty() && tex_key(&caps["tex"]).ends_with(&tail) {
                caps["math"].to_string()
            } else {
                caps[0].to_string()
            }
        })
        .into_owned()
}

/// Whether the page already prints this formula's source next to it.
///
/// A notation reference — KaTeX's own symbol tables among them — sets each
/// formula beside the TeX it was rendered from. Collapsing the rendering there
/// would state the same source twice, so the page's copy stands alone. The
/// `\text{…}` a renderer wraps a bare symbol in to typeset it is not part of
/// what the page claims to show, so it is not part of the comparison.
fn source_shown_beside(before: &str, after: &str, tex: &str) -> bool {
    let formula = bare_tex_key(tex);
    if formula.is_empty() {
        return false;
    }
    let neighbour = |pattern: &Regex, side: &str| {
        pattern
            .captures(side)
            .is_some_and(|caps| bare_tex_key(&caps[1]) == formula)
    };
    neighbour(&CODE_AHEAD_RE, after.trim_start()) || neighbour(&CODE_BEHIND_RE, before.trim_end())
}

fn bare_tex_key(tex: &str) -> String {
    let key = tex_key(tex);
    match key
        .strip_prefix(r"\text{")
        .and_then(|inner| inner.strip_suffix('}'))
        .filter(|inner| braces_balanced(inner))
    {
        Some(inner) => inner.to_string(),
        None => key,
    }
}

/// Whether the closing brace stripped above was the one that opened the group,
/// rather than an inner group's — `\text{a}+\text{b}` is not a wrapped symbol.
fn braces_balanced(tex: &str) -> bool {
    let mut depth = 0i32;
    for character in tex.chars() {
        match character {
            '{' => depth += 1,
            '}' if depth == 0 => return false,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

/// TeX reduced to what survives a round trip through a renderer's text output:
/// no markup, no `$` delimiters, one space between tokens.
fn tex_key(tex: &str) -> String {
    let text = TAG_RE.replace_all(tex, " ");
    html_unescape(&text)
        .replace('$', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether an annotation actually holds a formula. A renderer that mis-pairs
/// its `$$` delimiters hands KaTeX the prose *between* two formulas, which
/// then renders as a formula and would read as one — right down to a `math`
/// fence — unless the prose is handed back as prose.
fn is_tex(tex: &str) -> bool {
    tex.contains(['\\', '{', '^', '_', '='])
}

/// The TeX a KaTeX rendering annotates itself with, blank lines dropped and
/// every line trimmed. TeX ignores that whitespace; a fence does not.
fn annotated_tex(rendering: &str) -> Option<String> {
    let tex = html_unescape(ANNOTATION_RE.captures(rendering)?.get(1)?.as_str());
    let tex = tex
        .replace('\u{00a0}', " ")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!tex.is_empty()).then_some(tex)
}

/// Where the element opening at `start` ends, counting nested opens of the same
/// tag. `None` when the document never closes it.
fn element_end(html: &str, tag: &str, start: usize) -> Option<usize> {
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let mut depth = 0usize;
    let mut cursor = start;
    while cursor < html.len() {
        let next_open = html[cursor..].find(&open).map(|at| cursor + at);
        let next_close = html[cursor..].find(&close).map(|at| cursor + at);
        match (next_open, next_close) {
            (Some(at), close_at) if close_at.is_none_or(|close_at| at < close_at) => {
                depth += 1;
                cursor = at + open.len();
            }
            (_, Some(at)) => {
                depth -= 1;
                let end = html[at..].find('>').map(|gt| at + gt + 1)?;
                if depth == 0 {
                    return Some(end);
                }
                cursor = end;
            }
            _ => return None,
        }
    }
    None
}

fn has_class(classes: &str, wanted: &str) -> bool {
    classes.split_whitespace().any(|class| class == wanted)
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn escape_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Wrap orphan `<li>` elements (not nested inside `<ul>`, `<ol>`, or `<menu>`)
/// in `<ul>...</ul>`.
///
/// React/Tailwind renderers (such as ThreadNavigator) sometimes emit bare
/// `<div><li>...</li></div>` blocks without a list wrapper. trafilatura 0.6.0
/// only invokes its list handler on `<ul>`/`<ol>`/`<dl>`, so orphan `<li>`
/// elements are discarded while inline children lose their surrounding prose.
pub(crate) fn wrap_orphan_list_items(html: &str) -> Cow<'_, str> {
    if !LI_OPEN_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    let doc = Html::parse_document(html);
    let has_orphan = doc.select(&SEL_LI).any(|li| {
        li.parent()
            .and_then(ElementRef::wrap)
            .is_none_or(|parent| !matches!(parent.value().name(), "ul" | "ol" | "menu"))
    });
    if !has_orphan {
        return Cow::Borrowed(html);
    }

    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() + 64);
    let mut consumed = 0usize;
    let mut cursor = 0usize;
    let mut list_depth = 0usize;

    while cursor < bytes.len() {
        let Some(rel_lt) = html[cursor..].find('<') else {
            break;
        };
        let lt = cursor + rel_lt;
        let rest = &html[lt..];

        // Skip HTML comments.
        if rest.starts_with("<!--") {
            cursor = rest.find("-->").map_or(bytes.len(), |end| lt + end + 3);
            continue;
        }
        // Skip raw-text script/style blocks so string literals never perturb depth.
        if let Some(tag) = match_open_tag(rest, &["script", "style"]) {
            cursor = find_close_tag_end(html, tag, lt + 1 + tag.len()).unwrap_or(bytes.len());
            continue;
        }

        if let Some(tag) = match_open_tag(rest, &["ul", "ol", "menu"]) {
            let tag_end = rest.find('>').map_or(bytes.len(), |gt| lt + gt + 1);
            let self_closing = html[lt..tag_end]
                .trim_end_matches('>')
                .trim_end()
                .ends_with('/');
            if !self_closing {
                list_depth += 1;
            }
            cursor = tag_end.max(lt + 1 + tag.len());
            continue;
        }
        if let Some(tag) = match_close_tag(rest, &["ul", "ol", "menu"]) {
            list_depth = list_depth.saturating_sub(1);
            let tag_end = rest.find('>').map_or(bytes.len(), |gt| lt + gt + 1);
            cursor = tag_end.max(lt + 2 + tag.len());
            continue;
        }

        if list_depth == 0
            && match_open_tag(rest, &["li"]).is_some()
            && let Some(mut run_end) = element_end_ci(html, "li", lt)
        {
            // Coalesce consecutive whitespace-separated orphan <li> siblings into one <ul>.
            loop {
                let after = &html[run_end..];
                let ws_len = after.len() - after.trim_start().len();
                let next_start = run_end + ws_len;
                if match_open_tag(&html[next_start..], &["li"]).is_some()
                    && let Some(next_end) = element_end_ci(html, "li", next_start)
                {
                    run_end = next_end;
                } else {
                    break;
                }
            }
            out.push_str(&html[consumed..lt]);
            out.push_str("<ul>");
            out.push_str(&html[lt..run_end]);
            out.push_str("</ul>");
            consumed = run_end;
            cursor = run_end;
            continue;
        }

        cursor = lt + 1;
    }

    if consumed == 0 {
        return Cow::Borrowed(html);
    }
    out.push_str(&html[consumed..]);
    Cow::Owned(out)
}

/// Unwrap lightbox/media `<a><img ...></a>` wrappers into bare `<img ...>` tags.
///
/// trafilatura 0.6.0's `delete_by_link_density` drops containers like
/// `<div class="media-item"><a href="…jpg"><img src="…jpg"></a></div>` because
/// they hold one link and zero text, and double-emits `<a><img/></a>` placed
/// directly under `<article>`. Navigation and card links (`href="/other-post"`)
/// are left intact so navbar and related-post pruning continues to work.
pub(crate) fn unwrap_image_lightboxes(html: &str) -> Cow<'_, str> {
    if !A_OPEN_RE.is_match(html) || !IMG_OPEN_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    let mut changed = false;
    let out = ANCHOR_BLOCK_RE.replace_all(html, |caps: &regex::Captures| {
        let anchor_html = &caps[0];
        if !IMG_OPEN_RE.is_match(anchor_html) {
            return anchor_html.to_string();
        }
        if let Some(unwrapped) = try_unwrap_lightbox_anchor(anchor_html) {
            changed = true;
            unwrapped
        } else {
            anchor_html.to_string()
        }
    });
    if changed {
        Cow::Owned(out.into_owned())
    } else {
        Cow::Borrowed(html)
    }
}

fn try_unwrap_lightbox_anchor(anchor_html: &str) -> Option<String> {
    let frag = Html::parse_fragment(anchor_html);
    let anchor = frag.select(&SEL_A).next()?;
    if anchor.text().any(|text| !text.trim().is_empty()) {
        return None;
    }
    let mut imgs = anchor.select(&SEL_IMG);
    let img = imgs.next()?;
    if imgs.next().is_some() {
        return None;
    }
    let img_src = img.value().attr("src")?.trim();
    if img_src.is_empty() || img_src.to_ascii_lowercase().starts_with("data:") {
        return None;
    }
    if !is_lightbox_anchor(anchor, img_src) {
        return None;
    }

    let img_alt = img.value().attr("alt").unwrap_or("").trim();
    let aria_label = anchor
        .value()
        .attr("aria-label")
        .map(str::trim)
        .filter(|label| !label.is_empty());

    if img_alt.is_empty()
        && let Some(label) = aria_label
    {
        let mut attrs: Vec<(&str, &str)> = img.value().attrs().collect();
        attrs.sort_unstable_by_key(|(a, _)| *a);
        let mut rebuilt = String::from("<img");
        let mut wrote_alt = false;
        for (name, value) in attrs {
            if name.eq_ignore_ascii_case("alt") {
                rebuilt.push_str(&format!(r#" alt="{}""#, escape_attr(label)));
                wrote_alt = true;
            } else {
                rebuilt.push_str(&format!(r#" {name}="{}""#, escape_attr(value)));
            }
        }
        if !wrote_alt {
            rebuilt.push_str(&format!(r#" alt="{}""#, escape_attr(label)));
        }
        rebuilt.push('>');
        return Some(rebuilt);
    }

    IMG_TAG_RE.find(anchor_html).map(|m| m.as_str().to_string())
}

fn is_lightbox_anchor(anchor: ElementRef, img_src: &str) -> bool {
    if anchor.value().attrs().any(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.starts_with("data-lightbox") || lower.starts_with("data-fancybox")
    }) {
        return true;
    }
    let Some(href) = anchor.value().attr("href").map(str::trim) else {
        return true;
    };
    if href.is_empty()
        || href.starts_with('#')
        || href.to_ascii_lowercase().starts_with("javascript:")
        || href == img_src
    {
        return true;
    }
    has_image_extension(href)
}

fn has_image_extension(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp" | "tif" | "tiff"
    )
}

fn match_open_tag<'a>(slice: &str, names: &[&'a str]) -> Option<&'a str> {
    let after_lt = slice.as_bytes().strip_prefix(b"<")?;
    for &name in names {
        let nb = name.as_bytes();
        if after_lt.len() > nb.len()
            && after_lt[..nb.len()].eq_ignore_ascii_case(nb)
            && matches!(
                after_lt[nb.len()],
                b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/'
            )
        {
            return Some(name);
        }
    }
    None
}

fn match_close_tag<'a>(slice: &str, names: &[&'a str]) -> Option<&'a str> {
    let after_lt = slice.as_bytes().strip_prefix(b"</")?;
    for &name in names {
        let nb = name.as_bytes();
        if after_lt.len() > nb.len()
            && after_lt[..nb.len()].eq_ignore_ascii_case(nb)
            && matches!(after_lt[nb.len()], b' ' | b'\t' | b'\n' | b'\r' | b'>')
        {
            return Some(name);
        }
    }
    None
}

fn find_close_tag_end(html: &str, tag: &str, start: usize) -> Option<usize> {
    let mut cursor = start;
    while let Some(rel) = html[cursor..].find("</") {
        let pos = cursor + rel;
        if match_close_tag(&html[pos..], &[tag]).is_some() {
            return html[pos..].find('>').map(|gt| pos + gt + 1);
        }
        cursor = pos + 2;
    }
    None
}

/// Case-insensitive tag-boundary-aware variant of [`element_end`], so `<li`
/// never matches `<link>`.
fn element_end_ci(html: &str, tag: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut cursor = start;
    while let Some(rel) = html[cursor..].find('<') {
        let pos = cursor + rel;
        let rest = &html[pos..];
        if rest.starts_with("<!--") {
            cursor = rest.find("-->").map_or(html.len(), |end| pos + end + 3);
            continue;
        }
        if match_open_tag(rest, &[tag]).is_some() {
            let tag_end = rest.find('>').map(|gt| pos + gt + 1)?;
            let self_closing = html[pos..tag_end]
                .trim_end_matches('>')
                .trim_end()
                .ends_with('/');
            if !self_closing {
                depth += 1;
            }
            cursor = tag_end;
            continue;
        }
        if match_close_tag(rest, &[tag]).is_some() {
            let tag_end = rest.find('>').map(|gt| pos + gt + 1)?;
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(tag_end);
            }
            cursor = tag_end;
            continue;
        }
        cursor = pos + 1;
    }
    None
}

/// Give `<p>`-less markup real paragraphs for trafilatura's recall run.
///
/// Vue/React SSR shells render every block as `<div>`/`<span>`. trafilatura
/// then finds too little paragraph text and, in recall focus, rescues with its
/// baseline: the whole `<body>` as one `<p>` — nav, footer and body on a single
/// line, long enough to pass every gate. Python trafilatura 2.2 does the same;
/// it is the algorithm, not the port. With paragraphs present the baseline
/// lists them instead. Leaf `<div>`s — no block-level descendant, some text —
/// become `<p>`, attributes intact; nothing else changes. Pages that already
/// carry the paragraph text the crate looks for in recall focus are returned
/// untouched, so ordinary articles never see this. Precision focus never
/// reaches the baseline and keeps the markup as served: on a page with a few
/// hundred characters of `<p>` text it would otherwise start keeping
/// info-line and print-button `<div>`s it correctly ignores today.
pub(crate) fn paragraphize_leaf_divs(html: &str) -> Cow<'_, str> {
    if !DIV_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    let mut doc = Html::parse_document(html);
    let paragraph_text: usize = doc
        .select(&SEL_P)
        .flat_map(|p| p.text())
        .map(|text| text.chars().count())
        .sum();
    if paragraph_text >= SPARSE_PARAGRAPH_TEXT {
        return Cow::Borrowed(html);
    }
    let leaves: Vec<_> = doc
        .select(&SEL_DIV)
        .filter(|div| is_leaf_with_text(*div))
        .map(|div| div.id())
        .collect();
    if leaves.is_empty() {
        return Cow::Borrowed(html);
    }
    for id in leaves {
        if let Some(mut node) = doc.tree.get_mut(id)
            && let Node::Element(element) = node.value()
        {
            element.name.local = "p".into();
        }
    }
    Cow::Owned(doc.html())
}

fn is_leaf_with_text(div: ElementRef) -> bool {
    let has_block_descendant = div
        .descendants()
        .skip(1)
        .filter_map(ElementRef::wrap)
        .any(|element| is_block(element.value().name()));
    !has_block_descendant && div.text().any(|text| !text.trim().is_empty())
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "details"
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
            | "hr"
            | "li"
            | "main"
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

/// Rust trafilatura 0.3 can drop direct tail text after a blockquote. Return
/// only substantial tails that are actually absent from the selected Markdown.
pub(crate) fn missing_substantial_blockquote_tails(html: &str, markdown: &str) -> Vec<String> {
    let markdown_key = searchable_text(markdown);
    BLOCKQUOTE_TAIL_RE
        .captures_iter(html)
        .filter_map(|captures| captures.get(1))
        .map(|tail| visible_text(tail.as_str()))
        .filter(|tail| tail.chars().count() >= SUBSTANTIAL_BLOCKQUOTE_TAIL_TEXT)
        .map(|tail| searchable_text(&tail))
        .filter(|tail| !tail.is_empty() && !markdown_key.contains(tail))
        .collect()
}

fn visible_text_len(html: &str) -> usize {
    visible_text(html).chars().count()
}

fn visible_text(html: &str) -> String {
    let without_scripts = SCRIPT_RE.replace_all(html, " ");
    let without_styles = STYLE_RE.replace_all(&without_scripts, " ");
    let text = TAG_RE.replace_all(&without_styles, " ");
    html_unescape(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn searchable_text(text: &str) -> String {
    let words = text
        .chars()
        .map(|character| {
            if character.is_alphanumeric() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>();
    words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
#[path = "repair_tests.rs"]
mod tests;
