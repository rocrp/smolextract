//! What the library promises about whole pages, seen through its interface.

use smolextract::{Extraction, Selector, extract};

const URL: &str = "https://example.com/docs/page";
const LEAD: &str = "The recorder writes one file for each page that it visits, and it closes \
    that file as soon as the page is left, so that no page is lost when it stops.";
const TAIL: &str = "Files are never rewritten later, because a reader could be going through \
    them at that moment, and a reader expects the text it has seen to stay as it is.";

fn article(body: &str) -> Extraction {
    let html = format!(
        "<html><head><title>Recorder</title></head><body>\
         <nav><ul><li><a href=\"/\">Home</a></li><li><a href=\"/blog\">Blog</a></li></ul></nav>\
         <main><h1>Recorder</h1><p>{LEAD}</p>{body}<p>{TAIL}</p></main>\
         <footer><p>Copyright notice</p></footer></body></html>"
    );
    extract(&html, URL, Some("Recorder")).expect("the page has content")
}

/// The Markdown between the first and last paragraph.
fn middle(body: &str) -> String {
    let page = article(body).markdown;
    page.strip_prefix(LEAD)
        .and_then(|page| page.strip_suffix(TAIL))
        .unwrap_or_else(|| panic!("the paragraphs around it are not kept:\n{page}"))
        .trim()
        .to_string()
}

#[test]
fn chrome_is_dropped_and_the_blocks_are_reported() {
    let page = article("<h2>Limits</h2><p>One page at a time is recorded, never more.</p>");

    assert!(!page.markdown.contains("Blog") && !page.markdown.contains("Copyright"));
    let blocks: Vec<_> = page.blocks.iter().map(|b| (&*b.tag, &*b.text)).collect();
    assert_eq!(
        blocks[blocks.len() - 4..],
        [
            ("p", LEAD),
            ("h2", "Limits"),
            ("p", "One page at a time is recorded, never more."),
            ("p", TAIL),
        ]
    );
    assert_ne!(page.selector, Selector::BodyFallback);
}

#[test]
fn a_leading_title_is_left_out_also_when_it_is_a_link() {
    let html = format!(
        "<html><head><title>Recorder_2</title></head><body><main>\
         <h1><a href=\"/docs/page\">Recorder_2</a></h1><p>{LEAD}</p><p>{TAIL}</p></main></body></html>"
    );

    let page = extract(&html, URL, Some("Recorder_2")).unwrap().markdown;

    assert_eq!(page, format!("{LEAD}\n\n{TAIL}"));
}

#[test]
fn a_page_without_text_has_no_extraction() {
    assert!(
        extract(
            "<html><body><script>start()</script></body></html>",
            URL,
            None
        )
        .is_none()
    );
}

#[test]
fn a_card_link_is_written_on_its_heading() {
    let cards = middle(
        "<div><a href=\"/fuzzy\"><div><h3>Fuzzy mode</h3>\
         <p>Type a few letters and the page you meant is found.</p></div></a>\
         <a href=\"/text\"><div><h3>Text mode</h3>\
         <p>Convert units and currencies, then send the result on.</p></div></a></div>",
    );

    assert_eq!(
        cards,
        "### [Fuzzy mode](https://example.com/fuzzy)\n\n\
         Type a few letters and the page you meant is found.\n\n\
         ### [Text mode](https://example.com/text)\n\n\
         Convert units and currencies, then send the result on."
    );
}

#[test]
fn a_link_in_a_sentence_keeps_its_place() {
    assert_eq!(
        middle("<p>Read <a href=\"../faq\">the <em>questions</em></a>, then ask in the forum.</p>"),
        "Read [the *questions*](https://example.com/faq), then ask in the forum."
    );
}

#[test]
fn a_link_inside_code_stays_a_link() {
    assert_eq!(
        middle(
            "<p>Call <code><a href=\"/open\">open</a></code> before the first page is read.</p>"
        ),
        "Call [`open`](https://example.com/open) before the first page is read."
    );
}

/// Rows without the padding that lines the columns up.
fn rows(markdown: &str) -> Vec<String> {
    markdown
        .lines()
        .filter(|line| line.starts_with('|') && !line.contains("--"))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn a_table_without_a_header_keeps_its_first_row_as_data() {
    let table = middle(
        "<table><tr><td>Flash</td><td>512 KB</td></tr><tr><td>Memory</td><td>128 KB</td></tr>\
         <tr><td>Clock</td><td>80 MHz</td></tr></table>",
    );

    assert_eq!(
        rows(&table),
        [
            "| | |",
            "| Flash | 512 KB |",
            "| Memory | 128 KB |",
            "| Clock | 80 MHz |"
        ]
    );
}

#[test]
fn a_table_keeps_row_headers_spans_links_and_code() {
    let table = middle(
        "<table><tr><th>Type</th><th>Kind</th><th>Example</th></tr>\
         <tr><th rowspan=\"2\">Text</th><td><a href=\"/str\">str</a></td>\
         <td><pre>'one'\n\"two\"</pre></td></tr>\
         <tr><td>bytes</td><td><code>b'a|b'</code></td></tr></table>",
    );

    assert_eq!(
        rows(&table),
        [
            "| Type | Kind | Example |",
            "| Text | [str](https://example.com/str) | `'one'`<br>`\"two\"` |",
            "| | bytes | `b'a&#124;b'` |",
        ]
    );
}

#[test]
fn a_layout_table_is_not_a_table() {
    let page = middle(
        "<table><tr><td>1.</td><td></td><td>A recorder that never loses a page of yours</td></tr>\
         <tr><td colspan=\"2\"></td><td>12 points by a reader, two hours ago</td></tr>\
         <tr></tr>\
         <tr><td>2.</td><td></td><td>Why every reader should expect stable text</td></tr>\
         <tr><td colspan=\"2\"></td><td>9 points by a writer, three hours ago</td></tr></table>",
    );

    assert!(!page.contains('|'), "{page}");
    assert!(page.contains("A recorder that never loses a page of yours"));
}

#[test]
fn text_that_chrome_repeats_is_taken_from_the_content() {
    let html = format!(
        "<html><head><title>Recorder</title></head><body>\
         <div class=\"sidebar\"><ul><li><a href=\"/a\">Install the recorder first</a></li>\
         <li><a href=\"/b\">Remove it again</a></li></ul></div>\
         <article><h1>Recorder</h1><p>{LEAD}</p><h2>Install the recorder first</h2>\
         <p>{TAIL}</p></article></body></html>"
    );

    let page = extract(&html, URL, Some("Recorder")).unwrap().markdown;

    assert_eq!(
        page,
        format!("{LEAD}\n\n## Install the recorder first\n\n{TAIL}")
    );
}

#[test]
fn code_is_copied_exactly() {
    assert_eq!(
        middle(
            "<pre><code class=\"language-python\"><span>def</span> f(x):\n    \
             <span># not a heading</span>\n    return  x * 2\n</code></pre>"
        ),
        "```python\ndef f(x):\n    # not a heading\n    return  x * 2\n```"
    );
}

#[test]
fn nested_lists_stay_nested() {
    assert_eq!(
        middle(
            "<ol><li>Open the lid of the recorder<ul><li>Lift it by the edge</li></ul></li>\
             <li><p>Put the paper in</p><pre>feed --slow</pre></li></ol>"
        ),
        "1. Open the lid of the recorder\n   * Lift it by the edge\n\
         2. Put the paper in\n\n   ```\n   feed --slow\n   ```"
    );
}

#[test]
fn a_heading_with_nothing_kept_under_it_goes() {
    let html = format!(
        "<html><head><title>Recorder</title></head><body><main><h1>Recorder</h1>\
         <h2>Purpose</h2><p>{LEAD}</p><p>{TAIL}</p></main>\
         <aside><h2>Related reading</h2><ul><li><a href=\"/x\">Printers</a></li></ul></aside>\
         </body></html>"
    );

    let page = extract(&html, URL, Some("Recorder")).unwrap().markdown;

    assert_eq!(page, format!("## Purpose\n\n{LEAD}\n\n{TAIL}"));
}

#[test]
fn a_described_image_is_kept_and_a_decorative_one_is_not() {
    let page =
        article("<img src=\"/line.png\" alt=\"\"><img src=\"lid.png\" alt=\"The open lid\">");

    assert_eq!(page.images, 1);
    assert!(
        page.markdown
            .contains("![The open lid](https://example.com/docs/lid.png)")
    );
    assert!(!page.markdown.contains("line.png"));
}

#[test]
fn a_formula_is_written_once_as_tex() {
    assert_eq!(
        middle(
            "<p>Each sketch is a graph <math><semantics><mrow><mi>G</mi></mrow>\
             <annotation encoding=\"application/x-tex\">G=(V,E)</annotation></semantics></math> \
             with nodes and edges in it.</p>"
        ),
        "Each sketch is a graph `$G=(V,E)$` with nodes and edges in it."
    );
}

#[test]
fn like_items_that_only_styling_separates_stay_apart() {
    assert_eq!(
        middle(
            "<p><span class=\"meta\">1994</span><span class=\"meta\">2h 22m</span> is all the \
             film page says about it, <span class=\"w\">un</span><span class=\"w\">fortunately</span>.</p>"
        ),
        "1994 2h 22m is all the film page says about it, unfortunately."
    );
}
