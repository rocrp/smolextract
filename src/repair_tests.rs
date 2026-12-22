use super::*;

#[test]
fn leaf_divs_become_paragraphs_with_attributes_intact() {
    let html = r#"<html><body><div class="wrap"><div id="desc" data-v-1><span><span>Body text</span></span></div><div class="date">2026-08-24</div></div></body></html>"#;
    let out = paragraphize_leaf_divs(html);
    assert!(
        out.contains(r#"<span><span>Body text</span></span></p>"#),
        "{out}"
    );
    assert!(
        out.contains(r#"id="desc""#) && out.contains(r#"data-v-1="""#),
        "{out}"
    );
    assert!(
        !out.contains("<div id=") && !out.contains("<div data-v"),
        "{out}"
    );
    assert!(out.contains(r#"<p class="date">2026-08-24</p>"#), "{out}");
    assert!(
        out.contains(r#"<div class="wrap">"#),
        "container div must stay: {out}"
    );
}

#[test]
fn divs_with_block_descendants_or_no_text_stay_divs() {
    let html = r#"<div class="a"><div>inner</div></div><div class="b"><a><div>deep</div></a></div><div class="c"><img src="x.png"></div><div class="d">   </div>"#;
    let out = paragraphize_leaf_divs(html);
    assert!(
        out.contains(r#"<div class="a"><p>inner</p></div>"#),
        "{out}"
    );
    assert!(
        out.contains(r#"<div class="b"><a><p>deep</p></a></div>"#),
        "{out}"
    );
    assert!(
        out.contains(r#"<div class="c"><img src="x.png"></div>"#),
        "{out}"
    );
    assert!(out.contains(r#"<div class="d">   </div>"#), "{out}");
}

#[test]
fn pages_with_enough_paragraph_text_are_untouched() {
    let html = format!(
        "<html><body><p>{}</p><div>sidebar blurb</div></body></html>",
        "prose ".repeat(150)
    );
    assert!(matches!(paragraphize_leaf_divs(&html), Cow::Borrowed(_)));
}

#[test]
fn pages_without_leaf_divs_are_untouched() {
    assert!(matches!(
        paragraphize_leaf_divs("<html><body><p>only</p></body></html>"),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        paragraphize_leaf_divs("<div><ul><li>list</li></ul></div>"),
        Cow::Borrowed(_)
    ));
}

#[test]
fn substantial_noscript_is_unwrapped() {
    let inner = format!("<main><p>{}</p></main>", "reader text ".repeat(25));
    let html = format!("<html><body><noscript data-path=\"/x\">{inner}</noscript></body></html>");
    let rescued = rescue_noscript(&html);
    assert!(rescued.contains("<main><p>"));
    assert!(!rescued.contains("<noscript"));
}

#[test]
fn collapsed_whitespace_counts_toward_substantial_text() {
    let inner = format!("<article>{}</article>", vec!["word"; 41].join("\n   "));
    let html = format!("<noscript>{inner}</noscript>");
    let rescued = rescue_noscript(&html);
    assert!(rescued.contains("<article>"));
}

#[test]
fn short_warning_noscript_is_dropped() {
    let html =
        "<html><body><noscript>Please enable JavaScript.</noscript><main>Body</main></body></html>";
    let rescued = rescue_noscript(html);
    assert!(!rescued.contains("Please enable JavaScript"));
    assert!(rescued.contains("<main>Body</main>"));
}

#[test]
fn style_only_noscript_is_dropped() {
    let html = "<noscript><style>.hidden { display: none; }</style></noscript>";
    assert_eq!(rescue_noscript(html), "");
}

#[test]
fn iframe_only_noscript_is_dropped() {
    let html =
        r#"<noscript><iframe src="https://example.com/ns.html" height="0"></iframe></noscript>"#;
    assert_eq!(rescue_noscript(html), "");
}

#[test]
fn multiple_noscripts_are_processed_independently() {
    let long = "visible text ".repeat(30);
    let html = format!(
        "<noscript>short</noscript><section><noscript><article>{long}</article></noscript></section>"
    );
    let rescued = rescue_noscript(&html);
    assert!(!rescued.contains("short"));
    assert!(rescued.contains("<article>"));
    assert!(!rescued.contains("<noscript"));
}

#[test]
fn no_noscript_borrows_input() {
    let html = "<html><body>plain</body></html>";
    assert!(matches!(rescue_noscript(html), Cow::Borrowed(_)));
}

#[test]
fn detects_substantial_text_immediately_after_blockquote() {
    let html = r#"
        <blockquote>Quoted idea.</blockquote>
        [<a name="note-21">21</a>] Derived from a useful observation.<br><br>
        [<a name="note-22">22</a>] Next note.
    "#;
    assert_eq!(
        missing_substantial_blockquote_tails(html, r"\[20\] Earlier note."),
        ["21 derived from a useful observation"]
    );
}

#[test]
fn ignores_blockquote_tail_already_present_in_markdown() {
    let html = r#"
        <blockquote>Quoted idea.</blockquote>
        [<a name="note-21">21</a>] Derived from a useful observation.<br><br>
    "#;
    assert!(
        missing_substantial_blockquote_tails(html, r"\[21\] Derived from a useful observation.")
            .is_empty()
    );
}

#[test]
fn ignores_whitespace_after_blockquote() {
    assert!(
        missing_substantial_blockquote_tails(
            "<blockquote>Quoted idea.</blockquote>  <p>Next paragraph.</p>",
            ""
        )
        .is_empty()
    );
}

/// Two `<span class="katex">` — the rendering KaTeX writes and the glyph
/// tree inside it — around one annotation, as KaTeX emits them.
fn katex(display: bool, tex: &str) -> String {
    let wrapper = if display { "katex-display" } else { "katex" };
    format!(
        r#"<span class="{wrapper}"><span class="katex"><span class="katex-mathml"><math><semantics><mrow><mi>x</mi></mrow><annotation encoding="application/x-tex">{tex}</annotation></semantics></math></span><span class="katex-html" aria-hidden="true"><span class="mord">x</span></span></span></span>"#
    )
}

#[test]
fn katex_renderings_collapse_to_their_own_tex() {
    let html = format!(
        "<p>before {} after</p><p>{}</p>",
        katex(false, "c_i"),
        katex(true, "\n\\mu_1\n\n&gt;\n\\mu_2\n")
    );

    let out = collapse_katex(&html);

    assert_eq!(
        out,
        concat!(
            "<p>before <code>$c_i$</code> after</p>",
            r#"<p><pre class="language-math">\mu_1"#,
            "\n>\n",
            r"\mu_2</pre></p>"
        ),
        "{out}"
    );
}

#[test]
fn markup_without_katex_is_borrowed_untouched() {
    let html = "<p>no math here</p>";

    assert!(matches!(collapse_katex(html), Cow::Borrowed(_)));
}

#[test]
fn an_annotation_holding_only_prose_is_not_a_formula() {
    let html = format!("<p>{}</p>", katex(true, "\n\n还可以计算：\n\n"));

    let out = collapse_katex(&html);

    assert_eq!(out, "<p>还可以计算：</p>", "{out}");
}

#[test]
fn display_math_is_lifted_out_of_the_heading_wrapped_around_it() {
    let html = format!(
        r#"<h1 id="t"><div>{}</div></h1><p>next</p>"#,
        katex(true, r"\text{Brier}")
    );

    let out = collapse_katex(&html);

    assert_eq!(
        out, r#"<pre class="language-math">\text{Brier}</pre><p>next</p>"#,
        "{out}"
    );
}

#[test]
fn a_paragraph_restating_part_of_the_formula_beside_it_is_dropped() {
    let html = format!(
        "<p>{}</p><blockquote></blockquote><p>\\mu_2<br />\n$$</p><p>real prose</p>",
        katex(true, r"\mu_1 &gt; \mu_2")
    );

    let out = collapse_katex(&html);

    assert!(!out.contains("<p>\\mu_2"), "stranded tail kept: {out}");
    assert!(out.contains("<p>real prose</p>"), "prose dropped: {out}");
}

#[test]
fn a_paragraph_the_formula_does_not_account_for_is_kept() {
    let html = format!(
        "<p>{}</p><p>this prose merely follows the formula</p>",
        katex(true, r"\mu_1")
    );

    let out = collapse_katex(&html);

    assert!(
        out.contains("<p>this prose merely follows the formula</p>"),
        "{out}"
    );
}

#[test]
fn a_formula_followed_by_a_linked_explanation_keeps_the_complete_paragraph() {
    let paragraph = r##"<p>x <a href="#definition">is the input</a>.</p>"##;
    let html = format!("{}{paragraph}", katex(true, "x = 1"));
    let out = collapse_katex(&html);

    assert_eq!(
        out,
        format!(r#"<pre class="language-math">x = 1</pre>{paragraph}"#)
    );
}

#[test]
fn a_valid_repeated_variable_is_not_broken_renderer_output() {
    for paragraph in ["<p>x</p>", "<p><code>x</code></p>"] {
        let html = format!("{}{paragraph}", katex(true, "y = x"));
        let out = collapse_katex(&html);

        assert!(out.ends_with(paragraph), "{out}");
    }
}

#[test]
fn an_unclosed_or_unrelated_math_tail_is_preserved() {
    for paragraph in ["<p>x $$<p>next</p>", "<p>x $$</p>", "<p>z $$</p>"] {
        let html = format!("{}{paragraph}", katex(true, "x = y"));
        let out = collapse_katex(&html);

        assert!(out.ends_with(paragraph), "{out}");
    }
}

#[test]
fn a_formula_printed_beside_its_own_source_is_left_to_the_page() {
    let reference = format!(
        "<td>{} <code>\\overrightarrow{{AB}}</code></td>",
        katex(false, r"\overrightarrow{AB}")
    );

    let out = collapse_katex(&reference);

    assert_eq!(out, r"<td> <code>\overrightarrow{AB}</code></td>", "{out}");
}

#[test]
fn the_text_wrapper_a_renderer_typesets_a_bare_symbol_in_is_not_a_difference() {
    let reference = format!(
        r"<td><code>\'{{a}}</code> {}</td>",
        katex(false, r"\text{\'{a}}")
    );

    let out = collapse_katex(&reference);

    assert_eq!(out, r"<td><code>\'{a}</code> </td>", "{out}");
}

#[test]
fn a_formula_beside_unrelated_code_is_still_collapsed() {
    let prose = format!("<p>{} <code>compute()</code></p>", katex(false, "c_i"));

    let out = collapse_katex(&prose);

    assert_eq!(
        out, "<p><code>$c_i$</code> <code>compute()</code></p>",
        "{out}"
    );
}

/// Captured 2026-11-13 from `doc.rust-lang.org/edition-guide/rust-2024/index.html`:
/// mdBook mounts its CSS-hidden keyboard-shortcut popup at the top of `<body>`,
/// which trafilatura extracted in place of short `<main>` index pages.
#[test]
fn mdbook_help_popup_does_not_replace_a_short_chapter_index() {
    let html = r##"<!DOCTYPE HTML><html lang="en"><head><title>Rust 2024 - The Rust Edition Guide</title></head>
    <body>
    <div id="mdbook-help-container">
        <div id="mdbook-help-popup">
            <h2 class="mdbook-help-title">Keyboard shortcuts</h2>
            <div>
                <p>Press <kbd>←</kbd> or <kbd>→</kbd> to navigate between chapters</p>
                <p>Press <kbd>S</kbd> or <kbd>/</kbd> to search in the book</p>
                <p>Press <kbd>?</kbd> to show this help</p>
                <p>Press <kbd>Esc</kbd> to hide this help</p>
            </div>
        </div>
    </div>
    <div id="mdbook-content" class="content">
        <div id="mdbook-menu-bar" class="menu-bar sticky"><ul><li>Auto</li><li>Light</li><li>Rust</li><li>Coal</li><li>Navy</li><li>Ayu</li></ul></div>
        <main>
            <h1 id="rust-2024"><a class="header" href="#rust-2024">Rust 2024</a></h1>
            <div class="table-wrapper"><table><thead><tr><th>Info</th><th></th></tr></thead>
            <tbody><tr><td>Edition</td><td>2024</td></tr><tr><td>Version</td><td>1.85.0</td></tr></tbody></table></div>
        </main>
    </div></body></html>"##;

    let extracted = crate::extract(
        html,
        "https://doc.rust-lang.org/edition-guide/rust-2024/index.html",
        None,
    )
    .expect("chapter index extracts");

    assert!(
        !extracted.markdown.contains("Keyboard shortcuts"),
        "{}",
        extracted.markdown
    );
    assert!(
        !extracted.markdown.contains("Coal"),
        "{}",
        extracted.markdown
    );
    assert!(
        extracted.markdown.contains("| Edition | 2024 |"),
        "{}",
        extracted.markdown
    );
}

#[test]
fn valid_lists_are_borrowed_untouched_by_orphan_list_wrapper() {
    let html = r#"<html><head><link rel="stylesheet" href="/a.css"></head><body><ul><li>One</li><li>Two</li></ul><ol><li>Three</li></ol></body></html>"#;
    assert!(matches!(wrap_orphan_list_items(html), Cow::Borrowed(_)));
}

#[test]
fn orphan_list_items_are_wrapped_and_utf8_tags_never_panic() {
    let html = r#"<html><head><link rel="icon" href="/a.ico"></head><body><span>💭</span><div id="post-9"><li><b>Understanding gap.</b> Full explanation here.</li></div><div id="post-10"><li><b>Deployment gap.</b> Second explanation here.</li></div></body></html>"#;
    let wrapped = wrap_orphan_list_items(html);
    assert!(
        wrapped.contains(r#"<div id="post-9"><ul><li><b>Understanding gap.</b>"#),
        "{wrapped}"
    );
    assert!(
        wrapped.contains(r#"<div id="post-10"><ul><li><b>Deployment gap.</b>"#),
        "{wrapped}"
    );
    assert!(wrapped.contains("<span>💭</span>"), "{wrapped}");
}

#[test]
fn consecutive_orphan_list_items_share_one_list_wrapper() {
    let html = "<div><li>First</li>\n  <li>Second</li></div>";
    let wrapped = wrap_orphan_list_items(html);
    assert_eq!(
        wrapped,
        "<div><ul><li>First</li>\n  <li>Second</li></ul></div>"
    );
}

#[test]
fn lightbox_anchors_unwrap_while_navigation_and_captioned_links_stay() {
    let html = r#"
        <div class="media"><a href="https://pbs.twimg.com/media/abc.jpg" data-lightbox-url="https://pbs.twimg.com/media/abc.jpg"><img src="https://pbs.twimg.com/media/abc.jpg" alt="Media image"></a></div>
        <a href="/full.png" aria-label="System diagram"><img src="/thumb.png" alt=""></a>
        <a href="/other-post"><img src="/card.jpg" alt="Related article"></a>
        <a href="/photo.jpg"><img src="/photo.jpg" alt="Photo">View photo</a>
    "#;
    let out = unwrap_image_lightboxes(html);
    assert!(
        out.contains(
            r#"<div class="media"><img src="https://pbs.twimg.com/media/abc.jpg" alt="Media image"></div>"#
        ),
        "{out}"
    );
    assert!(
        out.contains(r#"<img alt="System diagram" src="/thumb.png">"#),
        "{out}"
    );
    assert!(
        out.contains(r#"<a href="/other-post"><img src="/card.jpg" alt="Related article"></a>"#),
        "navigation image link must stay wrapped: {out}"
    );
    assert!(
        out.contains(r#"<a href="/photo.jpg"><img src="/photo.jpg" alt="Photo">View photo</a>"#),
        "link with visible caption must stay wrapped: {out}"
    );
}
