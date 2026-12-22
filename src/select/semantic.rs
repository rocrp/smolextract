//! BeautifulSoup-style DOM walker (scraper). Ports `_bs4_extract`,
//! `_format_bs4_element`, `_table_to_markdown`, `_direct_inline_text`, and
//! `_try_semantic_extract` from extract.py. Used for the semantic-richer
//! candidate, image rescue, and the final body fallback.

use std::collections::{HashMap, HashSet};

use ego_tree::NodeId;
use scraper::node::Element;
use scraper::{ElementRef, Html};

use super::{MIN_CONTENT_DENSITY, MIN_CONTENT_LENGTH};
use crate::markdown::{is_decorative_alt, normalize_headings};

/// `_MIN_BLOCK_TEXT_LENGTH` — blocks shorter than this (char count) are dropped.
const MIN_BLOCK_TEXT_LENGTH: usize = 10;
const MIN_MAIN_TEXT_LENGTH: usize = 200;

// Selectors (all static, all valid → unwrap is safe).
sel!(SEL_MAIN, "main");
sel!(SEL_ARTICLE, "article");
sel!(SEL_ROLE_MAIN, r#"[role="main"]"#);
sel!(SEL_BODY, "body");
sel!(SEL_IMG, "img");
sel!(SEL_TITLE, "title");
sel!(SEL_H1, "h1");
sel!(SEL_CODE, "code");
sel!(SEL_TR, "tr");
sel!(SEL_TH, "th");
sel!(SEL_TD, "td");
sel!(SEL_THEAD, "thead");
sel!(SEL_TBODY, "tbody");
sel!(SEL_TH_TD, "th, td");

regex!(LANG_RE, r"(?i)(?:language|lang)[:\-](\w+)");
// NOTE: Python decomposes script/style/noscript from the soup before walking.
// scraper trees are immutable, so we strip them from the source instead. This
// mirrors the effect (subtree removed) for well-formed markup; malformed cases
// (e.g. `>` inside a script attribute, unclosed tags) may differ slightly.
regex!(SCRIPT_RE, r"(?is)<script\b[^>]*>.*?</script>");
regex!(STYLE_RE, r"(?is)<style\b[^>]*>.*?</style>");
regex!(NOSCRIPT_RE, r"(?is)<noscript\b[^>]*>.*?</noscript>");

/// Semantic tags iterated in document order (matches the Python `semantic` list).
fn is_semantic(name: &str) -> bool {
    matches!(
        name,
        "a" | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "blockquote"
            | "pre"
            | "img"
            | "div"
    )
}

/// `_INLINE_TAGS`.
fn is_inline(name: &str) -> bool {
    matches!(
        name,
        "strong"
            | "b"
            | "em"
            | "i"
            | "span"
            | "code"
            | "u"
            | "s"
            | "small"
            | "sub"
            | "sup"
            | "mark"
            | "a"
            | "br"
    )
}

/// Stable per-node identity (stands in for Python's `id(elem)`). The tree arena
/// is never mutated, so the address of an element's value is unique and stable.
fn nid(el: ElementRef) -> usize {
    el.value() as *const _ as usize
}

/// `elem.find_all(...)` semantics: descendant elements in document order,
/// excluding `el` itself.
fn descendant_elements<'a>(el: ElementRef<'a>) -> impl Iterator<Item = ElementRef<'a>> {
    let self_id = nid(el);
    el.descendants()
        .filter_map(ElementRef::wrap)
        .filter(move |e| nid(*e) != self_id)
}

/// `elem.get_text(sep, strip=...)`. With `strip`, each text node is trimmed and
/// empties dropped before joining (matches BeautifulSoup); otherwise raw nodes
/// are joined verbatim.
fn get_text(el: ElementRef, sep: &str, strip: bool) -> String {
    if strip {
        el.text()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(sep)
    } else {
        el.text().collect::<Vec<_>>().join(sep)
    }
}

/// `re.sub(r"\s+", " ", s).strip()`.
fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// urljoin against a (possibly empty) base. Empty/invalid base keeps `src`.
fn urljoin(base: &str, src: &str) -> String {
    if base.is_empty() {
        return src.to_string();
    }
    url::Url::parse(base)
        .ok()
        .and_then(|b| b.join(src).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| src.to_string())
}

fn strip_noise(html: &str) -> String {
    let s = SCRIPT_RE.replace_all(html, "");
    let s = STYLE_RE.replace_all(&s, "");
    NOSCRIPT_RE.replace_all(&s, "").into_owned()
}

fn filter_block(text: String) -> Option<String> {
    if text.chars().count() > MIN_BLOCK_TEXT_LENGTH {
        Some(text)
    } else {
        None
    }
}

/// `_direct_inline_text`: direct text children + fully-inline child elements.
/// Images count as inline here and render in place: Facebook draws an emoji as
/// an `<img>` inside the `<span>` holding the sentence it opens, and treating
/// that span as a block dropped the sentence.
fn direct_inline_text(div: ElementRef, base_url: &str, processed: &mut HashSet<usize>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for child in div.children() {
        let node = child.value();
        if let Some(text) = node.as_text() {
            parts.push(text.to_string());
        } else if node.is_element() {
            let child_el = ElementRef::wrap(child).unwrap();
            if !is_inline_run(child_el.value().name()) {
                continue;
            }
            // Skip if any descendant element is non-inline (Python `child.find(...)`).
            if descendant_elements(child_el).any(|d| !is_inline_run(d.value().name())) {
                continue;
            }
            parts.push(inline_markdown(child_el, base_url));
            processed.insert(nid(child_el));
            for d in descendant_elements(child_el) {
                processed.insert(nid(d));
            }
        }
    }
    let text = collapse_ws(&parts.concat());
    if text.chars().count() > MIN_BLOCK_TEXT_LENGTH {
        text
    } else {
        String::new()
    }
}

fn is_inline_run(name: &str) -> bool {
    is_inline(name) || name == "img"
}

/// An inline run's text nodes joined by spaces, with each image rendered where
/// it stands.
fn inline_markdown(el: ElementRef, base_url: &str) -> String {
    el.descendants()
        .filter_map(|node| match node.value() {
            scraper::Node::Text(text) => Some(text.to_string()),
            scraper::Node::Element(e) if e.name() == "img" => {
                format_element(ElementRef::wrap(node).unwrap(), base_url)
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `<div>` is a container (skip formatting, emit only direct inline text) when
/// it holds any semantic descendant, nested div, or table.
fn is_container_div(div: ElementRef) -> bool {
    descendant_elements(div).any(|e| {
        let n = e.value().name();
        is_semantic(n) || n == "table"
    })
}

/// `_format_bs4_element`.
fn format_element(el: ElementRef, base_url: &str) -> Option<String> {
    let name = el.value().name();
    match name {
        "img" => image_markdown(el, "", base_url),
        "a" => {
            let href = el.value().attr("href").unwrap_or("").trim();
            let text = get_text(el, " ", true);
            if text.is_empty()
                && let Some(image) =
                    descendant_elements(el).find(|child| child.value().name() == "img")
            {
                // A link holding only an image is named by its `aria-label`,
                // which then describes the image: Facebook's post photos are
                // `<a aria-label="May be an image of text"><img alt=""></a>`,
                // and an empty alt would read as decorative and be dropped.
                let label = el.value().attr("aria-label").unwrap_or("");
                return image_markdown(image, label, base_url);
            }
            if !href.is_empty() {
                let href = urljoin(base_url, href);
                let label = if text.is_empty() { href.clone() } else { text };
                Some(format!("[{}]({})", label, href))
            } else if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "pre" => {
            let lang = el
                .select(&SEL_CODE)
                .next()
                .and_then(|code| code.value().attr("class").map(str::to_string))
                .and_then(|cls| LANG_RE.captures(&cls).map(|c| c[1].to_lowercase()))
                .unwrap_or_default();
            let text = get_text(el, "", false);
            if text.is_empty() {
                None
            } else {
                Some(format!("```{lang}\n{text}\n```"))
            }
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let text = get_text(el, "", true);
            if text.is_empty() {
                return None;
            }
            let level = (name.as_bytes()[1] - b'0') as usize;
            Some(format!("{} {}", "#".repeat(level), text))
        }
        "li" => filter_block(format!("- {}", get_text(el, " ", true))),
        "blockquote" => {
            let inner = get_text(el, "", true);
            let text = if inner.is_empty() {
                String::new()
            } else {
                format!("> {inner}")
            };
            filter_block(text)
        }
        _ => filter_block(get_text(el, "", true)),
    }
}

/// `![alt](src)`, with `fallback_alt` standing in for a missing alt.
fn image_markdown(img: ElementRef, fallback_alt: &str, base_url: &str) -> Option<String> {
    let src = img.value().attr("src").unwrap_or("").trim();
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }
    let alt = img.value().attr("alt").unwrap_or("").trim();
    let alt = if alt.is_empty() {
        fallback_alt.trim()
    } else {
        alt
    };
    Some(format!("![{}]({})", alt, urljoin(base_url, src)))
}

/// `_table_to_markdown`.
fn table_to_markdown(table: ElementRef) -> String {
    let thead = table.select(&SEL_THEAD).next();
    let mut headers: Vec<String> = Vec::new();

    if let Some(thead) = thead {
        let header_rows: Vec<ElementRef> = thead.select(&SEL_TR).collect();
        if let Some(last) = header_rows.last() {
            for th in last.select(&SEL_TH) {
                headers.push(get_text(th, "", true));
            }
        }
    }
    if !headers.is_empty() && headers.iter().all(String::is_empty) {
        headers.clear();
    }
    if headers.is_empty()
        && let Some(first_row) = table.select(&SEL_TR).next()
    {
        for cell in first_row.select(&SEL_TH_TD) {
            headers.push(get_text(cell, "", true));
        }
    }

    let mut rows: Vec<String> = Vec::new();
    if !headers.is_empty() {
        push_row(&mut rows, &headers);
    }

    let data_rows: Vec<ElementRef> = match table.select(&SEL_TBODY).next() {
        Some(tbody) => tbody.select(&SEL_TR).collect(),
        None => table
            .select(&SEL_TR)
            .filter(|r| match thead {
                Some(th) => r
                    .parent()
                    .and_then(ElementRef::wrap)
                    .map(|p| nid(p) != nid(th))
                    .unwrap_or(true),
                None => true,
            })
            .collect(),
    };

    for tr in data_rows {
        if tr.value().attr("aria-hidden") == Some("true") {
            continue;
        }
        let mut cells: Vec<String> = tr
            .select(&SEL_TD)
            .map(|td| collapse_ws(&get_text(td, " ", true)))
            .collect();
        if cells.is_empty() {
            continue;
        }
        if headers.is_empty() {
            headers = (0..cells.len())
                .map(|i| format!("Column {}", i + 1))
                .collect();
            push_row(&mut rows, &headers);
        }
        if cells.len() < headers.len() {
            cells.resize(headers.len(), String::new());
        }
        cells.truncate(headers.len());
        rows.push(format!("| {} |", cells.join(" | ")));
    }

    if rows.len() > 2 {
        rows.join("\n")
    } else {
        String::new()
    }
}

/// Emit a header row plus its `---` separator.
fn push_row(rows: &mut Vec<String>, headers: &[String]) {
    rows.push(format!("| {} |", headers.join(" | ")));
    rows.push(format!("| {} |", vec!["---"; headers.len()].join(" | ")));
}

pub(crate) fn is_chrome(element: &Element) -> bool {
    matches!(element.name(), "nav" | "aside" | "footer")
        || element.attr("hidden").is_some()
        || element.attr("aria-hidden") == Some("true")
}

fn is_chrome_container(el: ElementRef) -> bool {
    is_chrome(el.value())
}

/// Whether `el` itself or any ancestor strictly inside `scope` is chrome
/// (`<nav>`, `<aside>`, `<footer>`, `[hidden]`, `[aria-hidden="true"]`).
fn in_chrome_within(el: ElementRef, scope: ElementRef) -> bool {
    let scope_id = nid(scope);
    let mut current = Some(el);
    while let Some(node) = current {
        if nid(node) == scope_id {
            break;
        }
        if is_chrome_container(node) {
            return true;
        }
        current = node.parent().and_then(ElementRef::wrap);
    }
    false
}

/// Visible text length inside `scope`, excluding chrome containers.
fn non_chrome_text_len(scope: ElementRef) -> usize {
    let mut total = 0usize;
    let scope_id = nid(scope);
    for node in scope.descendants() {
        let Some(text) = node.value().as_text() else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let in_chrome = node
            .ancestors()
            .filter_map(ElementRef::wrap)
            .take_while(|el| nid(*el) != scope_id)
            .any(is_chrome_container);
        if !in_chrome {
            total += trimmed.chars().count();
        }
    }
    total
}

/// Top-level `<article>` descendants inside `scope` (not nested inside another
/// `<article>` within `scope`, and not inside chrome).
fn top_level_articles<'a>(scope: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    let scope_id = nid(scope);
    descendant_elements(scope)
        .filter(|el| el.value().name() == "article")
        .filter(|el| !in_chrome_within(*el, scope))
        .filter(|el| {
            !el.ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|anc| nid(*anc) != scope_id)
                .any(|anc| anc.value().name() == "article")
        })
        .collect()
}

/// Descend through single-article wrappers (`<main>` → `<article id="thread">`
/// → `<article class="prose">`) while leaving multi-article feeds on the outer
/// container.
fn tighten_semantic_container<'a>(mut container: ElementRef<'a>) -> ElementRef<'a> {
    loop {
        let articles = top_level_articles(container);
        if articles.len() == 1 && non_chrome_text_len(articles[0]) >= MIN_MAIN_TEXT_LENGTH {
            container = articles[0];
        } else {
            return container;
        }
    }
}

fn find_main(doc: &Html) -> Option<ElementRef<'_>> {
    let outer = doc
        .select(&SEL_MAIN)
        .find(|m| non_chrome_text_len(*m) >= MIN_MAIN_TEXT_LENGTH)
        .or_else(|| {
            doc.select(&SEL_ROLE_MAIN)
                .find(|m| non_chrome_text_len(*m) >= MIN_MAIN_TEXT_LENGTH)
        })
        .or_else(|| {
            doc.select(&SEL_ARTICLE).find(|a| {
                !is_chrome_container(*a) && non_chrome_text_len(*a) >= MIN_MAIN_TEXT_LENGTH
            })
        })?;
    Some(tighten_semantic_container(outer))
}

/// The images that belong to the page's semantic container (`<main>`,
/// `[role="main"]` or `<article>`, without the chrome in it), each with its alt
/// text. Decorative ones are left out: they have no alt text or repeat `title`.
/// A page without such a container cannot show that an image is content.
pub(crate) fn content_images(doc: &Html, title: &str) -> HashMap<NodeId, String> {
    let Some(main) = find_main(doc) else {
        return HashMap::new();
    };
    let main_id = nid(main);
    let mut images = HashMap::new();
    for img in main.select(&SEL_IMG) {
        if in_chrome_within(img, main) {
            continue;
        }
        let src = img.value().attr("src").unwrap_or("").trim();
        if src.is_empty() || src.to_ascii_lowercase().starts_with("data:") {
            continue;
        }
        let mut alt = img.value().attr("alt").unwrap_or("").trim();
        if alt.is_empty() {
            // A link holding only an image is named by its `aria-label`, which
            // then describes the image, as on Facebook's post photos.
            alt = img
                .ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|ancestor| nid(*ancestor) != main_id)
                .find(|ancestor| {
                    ancestor.value().name() == "a" && get_text(*ancestor, " ", true).is_empty()
                })
                .and_then(|link| link.value().attr("aria-label"))
                .unwrap_or("")
                .trim();
        }
        if !is_decorative_alt(alt, title) {
            images.insert(img.id(), alt.to_string());
        }
    }
    images
}

/// The document's `<title>`, else its first `<h1>`.
fn own_title(doc: &Html) -> String {
    [&SEL_TITLE, &SEL_H1]
        .iter()
        .filter_map(|selector| doc.select(selector).next())
        .map(|element| element.text().collect::<String>().trim().to_string())
        .find(|title| !title.is_empty())
        .unwrap_or_default()
}

/// `_bs4_extract` → `(title, markdown_content)`. NOT normalized.
pub fn bs4_extract(html: &str, url: &str, allow_body_fallback: bool) -> (String, String) {
    let cleaned = strip_noise(html);
    let doc = Html::parse_document(&cleaned);
    let title = own_title(&doc);

    let (main, skip_chrome) = match find_main(&doc) {
        Some(m) => (m, true),
        None => {
            if !allow_body_fallback {
                return (title, String::new());
            }
            (
                doc.select(&SEL_BODY)
                    .next()
                    .unwrap_or_else(|| doc.root_element()),
                false,
            )
        }
    };

    let mut processed: HashSet<usize> = HashSet::new();
    let mut parts: Vec<String> = Vec::new();

    let semantic: Vec<ElementRef> = descendant_elements(main)
        .filter(|e| is_semantic(e.value().name()))
        .filter(|e| !skip_chrome || !in_chrome_within(*e, main))
        .collect();

    for elem in semantic {
        if processed.contains(&nid(elem)) {
            continue;
        }
        if elem.value().name() == "div" && is_container_div(elem) {
            let direct = direct_inline_text(elem, url, &mut processed);
            if !direct.is_empty() {
                parts.push(direct);
            }
            continue;
        }
        if let Some(text) = format_element(elem, url) {
            parts.push(text);
            processed.insert(nid(elem));
            for d in descendant_elements(elem).filter(|e| is_semantic(e.value().name())) {
                processed.insert(nid(d));
            }
        }
    }

    for tbl in descendant_elements(main)
        .filter(|e| e.value().name() == "table")
        .filter(|e| !skip_chrome || !in_chrome_within(*e, main))
    {
        let md = table_to_markdown(tbl);
        if !md.is_empty() {
            parts.push(md);
        }
    }

    (title, parts.join("\n\n"))
}

/// `_try_semantic_extract`: `main`/`article`/`[role=main]` only, no body
/// fallback, then apply the content-length + density gates and normalize.
/// Returns the title and the Markdown.
pub(crate) fn semantic_extract(
    html: &str,
    url: &str,
    title: Option<&str>,
) -> Option<(String, String)> {
    let (own_title, content) = bs4_extract(html, url, false);
    let title = title.map_or(own_title, str::to_string);
    if content.trim().chars().count() <= MIN_CONTENT_LENGTH {
        return None;
    }
    let density = content.chars().count() as f64 / html.chars().count().max(1) as f64;
    if density < MIN_CONTENT_DENSITY {
        return None;
    }
    let content = normalize_headings(&content, Some(&title));
    Some((title, content))
}
