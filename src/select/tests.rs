use super::trafilatura_run::restore_pre_blocks;
use super::*;

const URL: &str = "https://example.com/report";

#[test]
fn generic_candidate_removes_linked_image_without_empty_link_artifact() {
    let content = "Before.\n\n[![Diagram](/diagram.png)](/full-size)\n\nAfter.";
    let candidate = Candidate::new(
        Selector::TrafilaturaPrecision,
        "Report".into(),
        content,
        None,
    );

    assert_eq!(candidate.evidence, "Before.\n\nAfter.");
}

#[test]
fn readability_candidate_drops_images() {
    let prose = "This report explains the policy in enough detail for readability. ".repeat(8);
    let html = format!(
        "<html><head><title>Report</title></head><body><article><p>{prose}</p><img src=\"/diagram.png\" alt=\"Diagram\"></article></body></html>"
    );
    let candidate = Contest::new(&html, URL, None)
        .readability()
        .expect("readability candidate");

    assert!(!candidate.evidence.contains("diagram.png"));
    assert!(!candidate.evidence.contains("!["));
}

#[test]
fn nested_code_from_trafilatura_becomes_a_pre_block() {
    let restored = restore_pre_blocks("<p>a</p><code><code>x\n  y</code></code>", "");

    assert_eq!(restored, "<p>a</p><pre><code>x\n  y</code></pre>");
}

#[test]
fn inline_code_is_left_alone() {
    let html = "<p>use <code>a</code> here</p>";

    assert_eq!(restore_pre_blocks(html, ""), html);
}

#[test]
fn a_fence_language_stripped_upstream_is_restored_from_the_source() {
    let source = r#"<pre class="language-python"><code>print(1)</code></pre>"#;
    let stripped = "<code><code>print(1)</code></code>";

    let restored = restore_pre_blocks(stripped, source);

    assert_eq!(
        markdown::html_to_markdown(&restored),
        "```python\nprint(1)\n```"
    );
}

#[test]
fn a_code_text_claimed_by_two_languages_is_left_unlabelled() {
    let source = concat!(
        r#"<pre class="language-python"><code>x = 1</code></pre>"#,
        r#"<pre class="language-ruby"><code>x = 1</code></pre>"#,
    );

    let restored = restore_pre_blocks("<code><code>x = 1</code></code>", source);

    assert_eq!(markdown::html_to_markdown(&restored), "```\nx = 1\n```");
}
