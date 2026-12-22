//! Proofs that one Candidate for a page may replace another.

use std::collections::HashSet;

const MAX_EXPANSION_RATIO: f64 = 2.0;
const SEMANTIC_MIN_GAIN: usize = 500;
const SEMANTIC_MIN_RATIO: f64 = 2.0;
const SHINGLE: usize = 5;
const CONTAINMENT_MIN: f64 = 0.9;
/// One or two can be the site name or a page title said twice.
const HEADINGS_MIN: usize = 3;
const STRUCTURE_MIN_TOKENS: usize = 40;
/// Prose can be a byline or notice, so it must add a real share of the page.
/// Code and tables are never chrome.
const PROSE_MIN_GAIN: f64 = 0.1;
const CHROME_MAX_SHARE: f64 = 0.1;

regex!(MARKDOWN_ASSET_RE, r"(!?)\[[^\]]*\]\(([^)\s]+)\)");

regex!(LINK_TEXT_RE, r"\[([^\]]*)\]\([^)\s]+\)");

pub(super) fn is_controlled_expansion(baseline: &str, candidate: &str) -> bool {
    let baseline_tokens = evidence_tokens(baseline);
    let candidate_tokens = evidence_tokens(candidate);
    if baseline_tokens.is_empty() || candidate_tokens.len() <= baseline_tokens.len() {
        return false;
    }
    if candidate_tokens.len() as f64 > baseline_tokens.len() as f64 * MAX_EXPANSION_RATIO {
        return false;
    }

    let mut candidate_tokens = candidate_tokens.iter();
    baseline_tokens.iter().all(|token| {
        candidate_tokens
            .by_ref()
            .any(|candidate_token| candidate_token == token)
    })
}

pub(super) fn should_adopt_recall(
    baseline_title: &str,
    baseline: &str,
    candidate_title: &str,
    candidate: &str,
) -> bool {
    titles_compatible(baseline_title, candidate_title)
        && is_controlled_expansion(baseline, candidate)
        && preserves_markdown_assets(baseline, candidate)
}

/// Whether `candidate` holds the whole baseline plus structure it left out:
/// fenced code, tables, or prose under headings.
///
/// Unlike [`is_controlled_expansion`] this has no size limit and forgives the
/// odd missing token (a heading's anchor mark, say), because the proof is in
/// what was added. Loose lines and link lists are page chrome; a candidate
/// that brings more than a little of either is refused.
pub(super) fn restores_structure(baseline: &str, candidate: &str) -> bool {
    // Block by block: a gap between two baseline blocks is the very omission
    // under test, not a difference in what the baseline says.
    let baseline_blocks: Vec<_> = crate::markdown::blocks(baseline)
        .into_iter()
        .map(text_tokens)
        .collect();
    let known: HashSet<_> = baseline_blocks.iter().flat_map(|b| shingles(b)).collect();
    let candidate_tokens = text_tokens(candidate);
    let found: HashSet<_> = shingles(&candidate_tokens).collect();
    if known.is_empty()
        || (known.intersection(&found).count() as f64) < known.len() as f64 * CONTAINMENT_MIN
        || !preserves_markdown_assets(baseline, candidate)
    {
        return false;
    }

    let baseline_text = joined(&baseline_blocks.concat());
    let (mut blocks, mut prose, mut chrome) = (0, 0, 0);
    let mut headings = 0;
    let mut under_heading = false;
    for block in crate::markdown::blocks(candidate) {
        let tokens = text_tokens(block);
        if block.starts_with('#') {
            under_heading = true;
            headings += usize::from(!baseline_text.contains(&joined(&tokens)));
            continue;
        }
        let (seen, total) = shingles(&tokens).fold((0, 0), |(seen, total), shingle| {
            (seen + usize::from(known.contains(shingle)), total + 1)
        });
        let known_block = if total == 0 {
            // Too short to shingle: a UI label or menu entry unless the
            // baseline says it too.
            tokens.is_empty() || baseline_text.contains(&joined(&tokens))
        } else {
            seen * 2 >= total
        };
        if known_block {
            continue;
        }
        if block.starts_with("```") || crate::markdown::has_populated_table(block) {
            blocks += tokens.len();
        } else if total > 0 && under_heading && !is_link_list(block) {
            prose += tokens.len();
        } else {
            chrome += tokens.len();
        }
    }
    let baseline_len: usize = baseline_blocks.iter().map(Vec::len).sum();
    let gained = headings >= HEADINGS_MIN
        || blocks >= STRUCTURE_MIN_TOKENS
        || (prose >= STRUCTURE_MIN_TOKENS && prose as f64 >= baseline_len as f64 * PROSE_MIN_GAIN);
    gained && chrome as f64 <= (blocks + prose + chrome) as f64 * CHROME_MAX_SHARE
}

/// Evidence tokens of the text a reader sees: no images, no link targets.
fn text_tokens(markdown: &str) -> Vec<String> {
    evidence_tokens(&LINK_TEXT_RE.replace_all(&without_images(markdown), "$1"))
}

/// Every run of [`SHINGLE`] tokens: evidence that text is present, wherever it
/// sits in the document.
fn shingles(tokens: &[String]) -> impl Iterator<Item = &[String]> {
    tokens.windows(SHINGLE)
}

/// Tokens as one string in which only whole tokens can match.
fn joined(tokens: &[String]) -> String {
    format!(" {} ", tokens.join(" "))
}

/// Whether most of a block's words are link text.
fn is_link_list(block: &str) -> bool {
    let linked: usize = LINK_TEXT_RE
        .captures_iter(block)
        .map(|captures| evidence_tokens(&captures[1]).len())
        .sum();
    linked * 2 >= text_tokens(block).len()
}

pub(super) fn indicates_missing_content(baseline: &str, candidate: &str) -> bool {
    let baseline = evidence_tokens(&without_images(baseline));
    let candidate = evidence_tokens(&without_images(candidate));
    candidate.len() > baseline.len()
        && !candidate.iter().all(|token| {
            baseline
                .iter()
                .any(|baseline_token| baseline_token == token)
        })
}

pub(super) fn should_adopt_semantic(
    baseline_title: &str,
    baseline: &str,
    candidate_title: &str,
    candidate: &str,
) -> bool {
    if !titles_compatible(baseline_title, candidate_title) {
        return false;
    }
    let baseline_len = baseline.chars().count();
    let candidate_len = candidate.chars().count();
    candidate_len > baseline_len
        && candidate_len - baseline_len >= SEMANTIC_MIN_GAIN
        && candidate_len as f64 / baseline_len.max(1) as f64 >= SEMANTIC_MIN_RATIO
}

fn without_images(markdown: &str) -> String {
    MARKDOWN_ASSET_RE
        .replace_all(markdown, |captures: &regex::Captures| {
            if captures.get(1).is_some_and(|bang| bang.as_str() == "!") {
                String::new()
            } else {
                captures[0].to_string()
            }
        })
        .into_owned()
}

fn titles_compatible(left: &str, right: &str) -> bool {
    let left = evidence_tokens(left);
    let right = evidence_tokens(right);
    !left.is_empty() && left == right
}

fn preserves_markdown_assets(baseline: &str, candidate: &str) -> bool {
    crate::markdown::preserves_assets(baseline, candidate)
}

fn evidence_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut ascii_word = String::new();

    let flush_ascii_word = |tokens: &mut Vec<String>, word: &mut String| {
        if !word.is_empty() {
            tokens.push(std::mem::take(word));
        }
    };

    for character in text.chars() {
        if character.is_ascii_alphanumeric() {
            ascii_word.push(character.to_ascii_lowercase());
            continue;
        }
        flush_ascii_word(&mut tokens, &mut ascii_word);
        if !character.is_ascii() && !character.is_whitespace() {
            tokens.push(character.to_string());
        }
    }
    flush_ascii_word(&mut tokens, &mut ascii_word);
    tokens
}

#[cfg(test)]
mod tests {
    use super::is_controlled_expansion;

    #[test]
    fn accepts_ordered_cjk_expansion() {
        assert!(is_controlled_expansion(
            "住宅小区停车收费原则上实行市场调节价。",
            "住宅小区停车收费原则上实行市场调节价，其中未登记车位依法由业主决定。"
        ));
    }

    #[test]
    fn rejects_cjk_deletion_replacement_and_reordering() {
        let baseline = "甲乙丙丁🙂";
        for candidate in [
            "甲乙丁新增内容🙂",
            "甲乙替丁新增内容🙂",
            "乙甲丙丁新增内容🙂",
            "甲乙丙丁新增内容",
        ] {
            assert!(
                !is_controlled_expansion(baseline, candidate),
                "unexpectedly accepted {candidate:?}"
            );
        }
    }

    #[test]
    fn recall_cannot_flatten_a_link_into_plain_text() {
        assert!(!super::should_adopt_recall(
            "Device setup",
            "Read the [device guide](https://example.com/device) before setup.",
            "Device setup",
            "Read the device guide https://example.com/device before setup, then bind the device."
        ));
    }

    #[test]
    fn recall_cannot_flatten_a_table_into_prose() {
        assert!(!super::should_adopt_recall(
            "Inventory",
            "Inventory:\n\n| Name | Value |\n| --- | --- |\n| Sensor | Ready |",
            "Inventory",
            "Inventory: Name Value Sensor Ready with one extra detail and a fake | --- marker.",
        ));
    }

    #[test]
    fn recall_can_extend_a_preserved_table() {
        assert!(super::should_adopt_recall(
            "Inventory",
            "Inventory:\n\n| Name | Value |\n| --- | --- |\n| Sensor | Ready |",
            "Inventory",
            "Inventory:\n\n| Name | Value |\n| --- | --- |\n| Sensor | Ready |\n| Camera | Ready |\n\nDetails.",
        ));
    }

    #[test]
    fn recall_must_preserve_exact_fenced_code_content() {
        assert!(!super::should_adopt_recall(
            "Formula",
            "Formula:\n\n```rust\nx = a + b;\n```",
            "Formula",
            "Formula:\n\n```rust\nx a b extra\n```",
        ));
    }

    #[test]
    fn recall_can_expand_around_preserved_fenced_code() {
        assert!(super::should_adopt_recall(
            "Formula",
            "Formula:\n\n```rust\nx = a + b;\n```",
            "Formula",
            "Formula:\n\n```rust\nx = a + b;\n```\n\nDetails.",
        ));
    }

    const INTRO: &str =
        "Hotwords bias the decoder toward phrases that the model would otherwise miss.";

    #[test]
    fn missing_code_and_sections_are_restored_whatever_their_size() {
        let command = "sherpa-onnx --tokens=tokens.txt --hotwords-file=hotwords.txt test.wav ";
        let section = "Each line of the file holds one phrase and an optional boosting score. ";
        let candidate = format!(
            "{INTRO}\n\n## Usage\n\n{}\n\n```\n{}\n```",
            section.repeat(8),
            command.repeat(20)
        );
        assert!(super::restores_structure(INTRO, &candidate));
    }

    #[test]
    fn sections_missing_between_two_paragraphs_do_not_count_as_a_difference() {
        let paragraphs: Vec<String> = (0..12)
            .map(|n| format!("Step {n} loads model {n} from disk."))
            .collect();
        let section = "Each line of the file holds one phrase and an optional boosting score. ";
        let gap = format!("\n\n## Usage\n\n{}\n\n", section.repeat(8));
        assert!(super::restores_structure(
            &paragraphs.join("\n\n"),
            &paragraphs.join(&gap)
        ));
    }

    #[test]
    fn missing_section_headings_are_restored_without_other_gains() {
        let sections: Vec<String> = ["Proxy", "Updates", "Discovery"]
            .iter()
            .map(|name| format!("The {name} setting takes one of three values on every host."))
            .collect();
        let headed: Vec<String> = sections
            .iter()
            .zip(["Network access", "Release channel", "Finding hosts"])
            .map(|(text, title)| format!("## {title}\n\n{text}"))
            .collect();
        assert!(super::restores_structure(
            &sections.join("\n\n"),
            &headed.join("\n\n")
        ));
        assert!(!super::restores_structure(
            &sections.join("\n\n"),
            &sections.join("\n\n")
        ));
    }

    #[test]
    fn a_candidate_that_drops_the_baseline_restores_nothing() {
        let other = "Each line of the file holds one phrase and an optional boosting score. ";
        assert!(!super::restores_structure(
            INTRO,
            &format!("## Usage\n\n{}", other.repeat(20))
        ));
    }

    #[test]
    fn navigation_is_not_missing_structure() {
        let links: String = (0..40)
            .map(|n| format!("- [Another related story number {n}](https://example.com/{n})\n"))
            .collect();
        let loose = "Subscribe to our newsletter for weekly product news and offers. ".repeat(20);
        let labels = "Known Hosts\n\nSnippets\n\nNew host\n\n".repeat(20);
        for extra in [
            format!("## Related\n\n{links}"),
            format!("## Features\n\n{}\n\n{labels}", loose.trim()),
            loose.clone(),
        ] {
            let candidate = format!("{extra}\n\n{INTRO}");
            assert!(!super::restores_structure(INTRO, &candidate), "{candidate}");
        }
    }

    #[test]
    fn semantic_main_can_correct_a_wrong_short_precision_match() {
        assert!(super::should_adopt_semantic(
            "Binding Device",
            &"Short launch announcement. ".repeat(5),
            "Binding Device",
            &"Device binding must finish before connections are accepted. ".repeat(20),
        ));
    }
}
