//! HTML→Markdown conversion (htmd) plus the post-processing and heading
//! normalization from `_markdown.py`. htmd replaces markdownify; the custom
//! per-tag rules are approximated via htmd options + a normalization pass, then
//! tightened against the golden corpus.

use std::borrow::Cow;
use std::collections::HashMap;

use htmd::HtmlToMarkdown;
use htmd::options::{HeadingStyle, LinkStyle, Options};

regex!(PRE_BLOCK_RE, r"(?is)<pre\b([^>]*)>(.*?)</pre\s*>");
regex!(CODE_OPEN_RE, r"(?is)^<code\b([^>]*)>");
regex!(CLASS_ATTR_RE, r#"(?is)\bclass\s*=\s*["']([^"']*)["']"#);
regex!(
    LANG_CLASS_RE,
    r"^(?:language|lang|highlight-source)[:\-](.+)$"
);
regex!(TAG_RE, r"(?is)<[^>]+>");
regex!(MULTI_NEWLINE_RE, r"\n{3,}");
regex!(MULTI_SPACE_RE, r"(\S) {2,}");
regex!(WS_ONLY_LINE_RE, r"(?m)^\s+$");
regex!(TRAILING_RULE_RE, r"\n---\s*$");
regex!(HEADING_LINE_RE, r"^#{1,6}\s+");
regex!(
    BROKEN_NOTE_MARKER_RE,
    r"\\\[[ \t]*(?:\r?\n)+[ \t]*(\d+)[ \t]*\\\]"
);
regex!(MD_IMAGE_RESOLVE_RE, r"(!?)\[([^\]]*)\]\(([^)\s]+)\)");
regex!(
    MARKDOWN_IMAGE_RE,
    r#"!\[([^\]]*)\]\((?:<([^>]*)>|((?:\\.|[^)\s])+))(?:\s+"(?:\\"|[^"])*")?\)"#
);
regex!(
    LINKED_MARKDOWN_IMAGE_RE,
    r#"\[\s*!\[([^\]]*)\]\((?:<([^>]*)>|((?:\\.|[^)\s])+))(?:\s+"(?:\\"|[^"])*")?\)\s*\]\((?:<[^>]*>|(?:\\.|[^)\s])+)(?:\s+"(?:\\"|[^"])*")?\)"#
);
regex!(MARKDOWN_ASSET_RE, r"(!?)\[[^\]]*\]\(([^)\s]+)\)");

/// Schemes/prefixes Python's `convert_a` never rewrites.
const LINK_KEEP_PREFIXES: [&str; 7] = [
    "http://",
    "https://",
    "//",
    "#",
    "mailto:",
    "tel:",
    "javascript:",
];

/// Port of `_resolve_md_image_urls` + markdownify's `convert_a` urljoin:
/// resolve relative image AND link targets against the page URL; drop `data:`
/// image URIs.
pub(crate) fn resolve_md_image_urls(md: &str, base_url: &str) -> String {
    let base = url::Url::parse(base_url).ok();
    let join = |src: &str| -> String {
        base.as_ref()
            .and_then(|b| b.join(src).ok())
            .map(|u| u.to_string())
            .unwrap_or_else(|| src.to_string())
    };
    MD_IMAGE_RESOLVE_RE
        .replace_all(md, |caps: &regex::Captures| {
            let bang = &caps[1];
            let label = &caps[2];
            let src = caps[3].trim();
            let is_image = bang == "!";
            if is_image && src.starts_with("data:") {
                return String::new();
            }
            let keep = base_url.is_empty()
                || (is_image
                    && (src.starts_with("http://")
                        || src.starts_with("https://")
                        || src.starts_with("//")))
                || (!is_image && LINK_KEEP_PREFIXES.iter().any(|p| src.starts_with(p)));
            let resolved = if keep { src.to_string() } else { join(src) };
            format!("{bang}[{label}]({resolved})")
        })
        .into_owned()
}

/// Build the shared converter. ATX headings + inlined links to match the
/// Python `CustomMarkdownConverter` defaults.
fn converter() -> HtmlToMarkdown {
    HtmlToMarkdown::builder()
        .options(Options {
            heading_style: HeadingStyle::Atx,
            link_style: LinkStyle::Inlined,
            // Nested content is indented by the width of the marker.
            ul_bullet_spacing: 1,
            ol_number_spacing: 1,
            ..Default::default()
        })
        // Site readers hand raw rendered markup, whose inline scripts would
        // otherwise read as prose.
        .skip_tags(vec!["script", "style"])
        .build()
}

/// Convert HTML to Markdown: ATX headings, inline links, fenced code. Links
/// stay as written.
pub fn html_to_markdown(html: &str) -> String {
    let markdown = converter()
        .convert(&normalize_pre_blocks(html))
        .unwrap_or_default();
    post_process(&markdown)
}

/// Put every `<pre>` into the one shape htmd fences.
///
/// htmd has no `<pre>` rule at all: it fences a `<code>` whose parent is a
/// `<pre>`, and otherwise walks the children as prose. So a `<pre>` with no
/// `<code>` inside — a mermaid diagram, ASCII art, a plain shell transcript —
/// comes out unfenced, and `collapse_prose_whitespace` then eats the very
/// indentation the tag existed to preserve. Wrapping the contents restores
/// both.
///
/// The language rides along in the same pass. htmd reads only a
/// `language-` class (off the `<code>`, else the `<pre>`), so the other
/// conventions in the wild — `lang-rust`, `highlight-source-rust`, and the
/// bare `mermaid` that mermaid.js itself selects on — are rewritten into it.
fn normalize_pre_blocks(html: &str) -> Cow<'_, str> {
    if !PRE_BLOCK_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    PRE_BLOCK_RE.replace_all(html, |caps: &regex::Captures| {
        let attrs = &caps[1];
        let inner = &caps[2];
        // An empty `<pre>` is layout, not a code block; fencing it would add a
        // pair of backticks around nothing.
        if code_text(inner).is_empty() {
            return String::new();
        }
        let open = match block_language(attrs, inner) {
            Some(language) => format!(r#"<pre class="language-{language}">"#),
            None => format!("<pre{attrs}>"),
        };
        if has_code_child(inner) {
            format!("{open}{inner}</pre>")
        } else {
            format!("{open}<code>{inner}</code></pre>")
        }
    })
}

/// Hand a fence language back to the code blocks that lost theirs upstream.
///
/// trafilatura strips every attribute off a code block, so a `<pre>`'s
/// language class never survives to the converter. The block's *text* does,
/// and it identifies the block, so `source` is mined for `text → language` and
/// the answer re-attached. A text that appears twice under two languages is
/// dropped rather than guessed at.
pub(crate) fn restore_fence_languages<'a>(html: &'a str, source: &str) -> Cow<'a, str> {
    if !PRE_BLOCK_RE.is_match(html) {
        return Cow::Borrowed(html);
    }
    let mut languages: HashMap<String, Option<String>> = HashMap::new();
    for caps in PRE_BLOCK_RE.captures_iter(source) {
        let Some(language) = block_language(&caps[1], &caps[2]) else {
            continue;
        };
        let text = code_text(&caps[2]);
        if text.is_empty() {
            continue;
        }
        languages
            .entry(text)
            .and_modify(|known| {
                if known.as_deref() != Some(language.as_str()) {
                    *known = None;
                }
            })
            .or_insert(Some(language));
    }
    if languages.is_empty() {
        return Cow::Borrowed(html);
    }

    PRE_BLOCK_RE.replace_all(html, |caps: &regex::Captures| {
        let attrs = &caps[1];
        let inner = &caps[2];
        match block_language(attrs, inner) {
            // It kept its own language; nothing to restore.
            Some(_) => caps[0].to_string(),
            None => match languages.get(&code_text(inner)).and_then(Option::as_deref) {
                Some(language) => format!(r#"<pre class="language-{language}">{inner}</pre>"#),
                None => caps[0].to_string(),
            },
        }
    })
}

/// The language a `<pre>` declares, on itself or on its `<code>` child.
fn block_language(attrs: &str, inner: &str) -> Option<String> {
    fence_language(attrs).or_else(|| fence_language(&code_attrs(inner)))
}

/// A code block's text, normalized enough to match the same block across the
/// markup rewrites upstream — tags dropped, entities resolved, runs of
/// whitespace collapsed.
fn code_text(inner: &str) -> String {
    let text = TAG_RE.replace_all(inner, " ");
    crate::text::html_unescape(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The opening `<code>` tag's attributes, when the block is already wrapped.
fn code_attrs(inner: &str) -> String {
    CODE_OPEN_RE
        .captures(inner.trim_start())
        .map_or_else(String::new, |caps| caps[1].to_string())
}

fn has_code_child(inner: &str) -> bool {
    CODE_OPEN_RE.is_match(inner.trim_start())
}

/// The fence language a tag's attributes declare, in whichever convention.
fn fence_language(attrs: &str) -> Option<String> {
    let class = CLASS_ATTR_RE.captures(attrs)?[1].to_ascii_lowercase();
    class.split_whitespace().find_map(|token| {
        if token == "mermaid" {
            return Some(token.to_string());
        }
        LANG_CLASS_RE
            .captures(token)
            .map(|caps| caps[1].to_string())
            .filter(|language| !language.is_empty())
    })
}

/// Tag every line with whether it belongs to a fenced code block, delimiters
/// included. Inside a fence, whitespace and a leading `#` are content — every
/// whole-document rewrite below has to skip them.
fn tag_fenced(md: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut in_fence = false;
    md.split('\n').map(move |line| {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            return (line, true);
        }
        (line, in_fence)
    })
}

fn collapse_whitespace(prose: &str) -> String {
    let s = MULTI_NEWLINE_RE.replace_all(prose, "\n\n");
    // Spaces that start a line nest a list.
    let s = MULTI_SPACE_RE.replace_all(&s, "$1 ");
    WS_ONLY_LINE_RE.replace_all(&s, "").into_owned()
}

/// Collapse blank lines and runs of spaces in prose, leaving fenced code blocks
/// byte for byte intact — collapsing spaces inside one destroys indentation,
/// and ASCII diagrams with it.
fn collapse_prose_whitespace(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut prose: Vec<&str> = Vec::new();
    for (line, fenced) in tag_fenced(md) {
        if !fenced {
            prose.push(line);
            continue;
        }
        if !prose.is_empty() {
            out.push_str(&collapse_whitespace(&prose.join("\n")));
            out.push('\n');
            prose.clear();
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&collapse_whitespace(&prose.join("\n")));
    out
}

/// Port of `CustomMarkdownConverter.convert`'s tail: nbsp→space, collapse
/// blank lines and runs of spaces, blank whitespace-only lines, drop a trailing
/// `---`, then strip.
fn post_process(md: &str) -> String {
    let s = md.replace('\u{00a0}', " ");
    let s = BROKEN_NOTE_MARKER_RE
        .replace_all(&s, |caps: &regex::Captures| format!(r"\[{}\]", &caps[1]));
    let s = collapse_prose_whitespace(&s);
    let s = TRAILING_RULE_RE.replace(&s, "");
    s.trim().to_string()
}

/// Whether `markdown` contains any Markdown image syntax.
pub(crate) fn has_images(markdown: &str) -> bool {
    LINKED_MARKDOWN_IMAGE_RE.is_match(markdown) || MARKDOWN_IMAGE_RE.is_match(markdown)
}

/// Whether `alt` carries no content (empty or merely repeats `title`).
pub(crate) fn is_decorative_alt(alt: &str, title: &str) -> bool {
    let alt = alt.trim();
    if alt.is_empty() {
        return true;
    }
    let normalized_title = normalize_label(title);
    !normalized_title.is_empty() && normalize_label(alt) == normalized_title
}

/// Remove every Markdown image. Generic extractors cannot prove that an image
/// belongs to the selected body; only an explicit semantic container may
/// contribute images.
pub(crate) fn remove_images(markdown: &str) -> String {
    if !has_images(markdown) {
        return markdown.to_string();
    }
    let filtered = LINKED_MARKDOWN_IMAGE_RE.replace_all(markdown, "");
    let filtered = MARKDOWN_IMAGE_RE.replace_all(&filtered, "");
    MULTI_NEWLINE_RE
        .replace_all(filtered.trim(), "\n\n")
        .into_owned()
}

/// Drop Markdown images that carry no content: empty alt text or alt text that
/// merely repeats the extracted page title. Descriptive images are unchanged.
pub(crate) fn remove_decorative_images(markdown: &str, title: &str) -> String {
    let normalized_title = normalize_label(title);
    let mut removed = false;
    let is_decorative = |caps: &regex::Captures| {
        let alt = caps.get(1).map_or("", |m| m.as_str()).trim();
        alt.is_empty() || (!normalized_title.is_empty() && normalize_label(alt) == normalized_title)
    };
    let filtered = LINKED_MARKDOWN_IMAGE_RE.replace_all(markdown, |caps: &regex::Captures| {
        if is_decorative(caps) {
            removed = true;
            String::new()
        } else {
            caps[0].to_string()
        }
    });
    let filtered = MARKDOWN_IMAGE_RE.replace_all(&filtered, |caps: &regex::Captures| {
        if is_decorative(caps) {
            removed = true;
            String::new()
        } else {
            caps[0].to_string()
        }
    });
    if !removed {
        return markdown.to_string();
    }
    MULTI_NEWLINE_RE
        .replace_all(filtered.trim(), "\n\n")
        .into_owned()
}

pub(crate) fn meaningful_image_count(markdown: &str, title: &str) -> usize {
    let normalized_title = normalize_label(title);
    MARKDOWN_IMAGE_RE
        .captures_iter(markdown)
        .filter(|captures| {
            let alt = captures
                .get(1)
                .map_or("", |capture| capture.as_str())
                .trim();
            !alt.is_empty()
                && (normalized_title.is_empty() || normalize_label(alt) != normalized_title)
        })
        .count()
}

/// A candidate preserves assets when it retains every linked/image target,
/// every real Markdown table, and every fenced-code block from the baseline.
pub(crate) fn preserves_assets(baseline: &str, candidate: &str) -> bool {
    let candidate_assets = markdown_asset_counts(candidate);
    markdown_asset_counts(baseline)
        .into_iter()
        .all(|(asset, count)| candidate_assets.get(&asset).copied().unwrap_or_default() >= count)
        && preserves_blocks(baseline, candidate)
}

/// Whether `candidate` retains every real Markdown table and fenced-code block
/// present in `baseline`.
pub(crate) fn preserves_blocks(baseline: &str, candidate: &str) -> bool {
    preserves_tables(baseline, candidate) && preserves_fenced_code(baseline, candidate)
}

/// The blank-line separated blocks of `markdown`, each fenced code block whole.
pub(crate) fn blocks(markdown: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut start = None;
    let mut fenced = false;
    let mut offset = 0;
    for line in markdown.split_inclusive('\n') {
        let fence = line.trim_start().starts_with("```");
        if (line.trim().is_empty() || fence)
            && !fenced
            && let Some(from) = start.take()
        {
            blocks.push(markdown[from..offset].trim());
        }
        if fence || !line.trim().is_empty() {
            start.get_or_insert(offset);
        }
        offset += line.len();
        if fence {
            if fenced && let Some(from) = start.take() {
                blocks.push(markdown[from..offset].trim());
            }
            fenced = !fenced;
        }
    }
    if let Some(from) = start {
        blocks.push(markdown[from..].trim());
    }
    blocks
}

/// Whether `markdown` contains at least one populated Markdown table (header,
/// separator, and at least one data row).
pub fn has_populated_table(markdown: &str) -> bool {
    markdown_tables(markdown)
        .iter()
        .any(|table| !table.rows.is_empty())
}

fn markdown_asset_counts(markdown: &str) -> HashMap<(bool, String), usize> {
    let mut counts = HashMap::new();
    for captures in MARKDOWN_ASSET_RE.captures_iter(markdown) {
        let signature = (
            captures.get(1).is_some_and(|bang| bang.as_str() == "!"),
            captures[2].to_string(),
        );
        *counts.entry(signature).or_default() += 1;
    }
    counts
}

#[derive(Clone, PartialEq, Eq)]
struct MarkdownTable {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn preserves_tables(baseline: &str, candidate: &str) -> bool {
    let mut candidate_tables = markdown_tables(candidate);
    for baseline_table in markdown_tables(baseline) {
        let Some(index) = candidate_tables
            .iter()
            .position(|candidate_table| table_contains(candidate_table, &baseline_table))
        else {
            return false;
        };
        candidate_tables.remove(index);
    }
    true
}

fn table_contains(candidate: &MarkdownTable, baseline: &MarkdownTable) -> bool {
    if candidate.header != baseline.header {
        return false;
    }
    let mut candidate_rows = candidate.rows.iter();
    baseline.rows.iter().all(|baseline_row| {
        candidate_rows
            .by_ref()
            .any(|candidate_row| candidate_row == baseline_row)
    })
}

fn markdown_tables(markdown: &str) -> Vec<MarkdownTable> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut tables = Vec::new();
    let mut index = 0;
    while index + 1 < lines.len() {
        let Some(header) = table_row(lines[index]) else {
            index += 1;
            continue;
        };
        if !is_table_separator(lines[index + 1], header.len()) {
            index += 1;
            continue;
        }

        let mut rows = Vec::new();
        index += 2;
        while index < lines.len() {
            let Some(row) = table_row(lines[index]) else {
                break;
            };
            if row.len() != header.len() {
                break;
            }
            rows.push(row);
            index += 1;
        }
        tables.push(MarkdownTable { header, rows });
    }
    tables
}

fn table_row(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    if !line.contains('|') {
        return None;
    }
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let cells: Vec<String> = line
        .split('|')
        .map(|cell| cell.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    (cells.len() >= 2).then_some(cells)
}

fn is_table_separator(line: &str, columns: usize) -> bool {
    let Some(cells) = table_row(line) else {
        return false;
    };
    cells.len() == columns
        && cells.iter().all(|cell| {
            let dashes = cell.trim().trim_start_matches(':').trim_end_matches(':');
            dashes.len() >= 3 && dashes.chars().all(|character| character == '-')
        })
}

#[derive(Hash, PartialEq, Eq)]
struct FencedCode {
    info: String,
    content: String,
}

fn preserves_fenced_code(baseline: &str, candidate: &str) -> bool {
    let candidate_blocks = fenced_code_counts(candidate);
    fenced_code_counts(baseline)
        .into_iter()
        .all(|(block, count)| candidate_blocks.get(&block).copied().unwrap_or_default() >= count)
}

fn fenced_code_counts(markdown: &str) -> HashMap<FencedCode, usize> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut blocks = HashMap::new();
    let mut index = 0;
    while index < lines.len() {
        let Some((marker, marker_len, info)) = opening_fence(lines[index]) else {
            index += 1;
            continue;
        };
        let content_start = index + 1;
        index = content_start;
        while index < lines.len() && !is_closing_fence(lines[index], marker, marker_len) {
            index += 1;
        }
        if index == lines.len() {
            break;
        }
        let block = FencedCode {
            info,
            content: lines[content_start..index].join("\n"),
        };
        *blocks.entry(block).or_default() += 1;
        index += 1;
    }
    blocks
}

fn opening_fence(line: &str) -> Option<(char, usize, String)> {
    let line = line.trim_start();
    let marker = line.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let marker_len = line
        .chars()
        .take_while(|character| *character == marker)
        .count();
    if marker_len < 3 {
        return None;
    }
    let info = line[marker_len..].trim().to_string();
    Some((marker, marker_len, info))
}

fn is_closing_fence(line: &str, marker: char, minimum_len: usize) -> bool {
    let line = line.trim();
    line.chars().count() >= minimum_len && line.chars().all(|character| character == marker)
}

fn normalize_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Drop a first-line `# ` heading that repeats the title, make every other h1
/// an h2, and trim headings at the end, which have nothing under them.
pub(crate) fn normalize_headings(markdown: &str, title: Option<&str>) -> String {
    let mut markdown = demote_headings(markdown, title.unwrap_or_default());
    loop {
        let last = markdown.rfind('\n').map_or(0, |at| at + 1);
        if markdown.is_empty() || !HEADING_LINE_RE.is_match(markdown[last..].trim()) {
            return markdown;
        }
        markdown.truncate(last);
        markdown.truncate(markdown.trim_end().len());
    }
}

/// Drop a first-line `# ` heading that repeats the title and make every other
/// h1 an h2: the title is the page's only h1.
pub(crate) fn demote_headings(markdown: &str, title: &str) -> String {
    let title = title.trim().to_lowercase();
    let markdown = markdown.trim_start();
    let (first, rest) = markdown.split_once('\n').unwrap_or((markdown, ""));
    let repeats_title = first
        .strip_prefix("# ")
        .is_some_and(|heading| heading.trim().to_lowercase() == title);
    let markdown = if repeats_title { rest } else { markdown };
    // `# ` inside a fence is a shell or Python comment, not a heading.
    let lines: Vec<String> = tag_fenced(markdown)
        .map(|(line, fenced)| match line.strip_prefix("# ") {
            Some(heading) if !fenced => format!("## {heading}"),
            _ => line.to_string(),
        })
        .collect();
    MULTI_NEWLINE_RE
        .replace_all(&lines.join("\n"), "\n\n")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_process_collapses_prose_but_not_code() {
        let md = "a    b\n\n```\n    indented\n\tkept    spaced\n```\n\nc    d";

        let out = post_process(md);

        assert_eq!(
            out,
            "a b\n\n```\n    indented\n\tkept    spaced\n```\n\nc d"
        );
    }

    #[test]
    fn heading_demotion_skips_comments_inside_fences() {
        let md = "# Real Heading\n\n```bash\n# not a heading\nls\n```";

        let out = normalize_headings(md, None);

        assert_eq!(out, "## Real Heading\n\n```bash\n# not a heading\nls\n```");
    }

    #[test]
    fn a_pre_without_a_code_child_is_still_fenced() {
        let html = "<pre>bare\n    indented</pre>";

        let md = html_to_markdown(html);

        assert_eq!(md, "```\nbare\n    indented\n```");
    }

    #[test]
    fn a_pre_declares_its_fence_language_in_any_of_the_usual_conventions() {
        for (html, expected) in [
            (r#"<pre class="mermaid">flowchart LR</pre>"#, "mermaid"),
            (r#"<pre class="lang-js"><code>a</code></pre>"#, "js"),
            (r#"<pre class="highlight-source-shell">ls</pre>"#, "shell"),
            (
                r#"<pre><code class="language-rust">let x = 1;</code></pre>"#,
                "rust",
            ),
        ] {
            let md = html_to_markdown(html);
            assert!(
                md.starts_with(&format!("```{expected}\n")),
                "{html} produced {md:?}"
            );
        }
    }

    #[test]
    fn an_empty_pre_is_layout_rather_than_an_empty_fence() {
        let md = html_to_markdown("<p>a</p><pre>  </pre><p>b</p>");

        assert_eq!(md, "a\n\nb");
    }

    #[test]
    fn a_leading_heading_that_repeats_the_title_is_dropped() {
        let page = "# Field Notes\n\nText.\n\n# Methods\n\nMore.\n\n## See also";
        assert_eq!(
            demote_headings(page, "field notes"),
            "Text.\n\n## Methods\n\nMore.\n\n## See also"
        );
        assert_eq!(
            normalize_headings(page, Some("Other")),
            "## Field Notes\n\nText.\n\n## Methods\n\nMore."
        );
    }
}
