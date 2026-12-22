//! Readability fallback via `dom_smoothie` (Mozilla Readability port). Used when
//! trafilatura yields nothing — the role of `_readability_extract` in
//! extract.py. Applies the same text-length + density gate.

use dom_smoothie::{Config, Readability};

use super::{MIN_CONTENT_DENSITY, MIN_CONTENT_LENGTH};

pub struct ReadabilityResult {
    pub title: String,
    pub content_html: String,
}

/// Run dom_smoothie; return `None` on failure or when content is too sparse
/// relative to the source HTML.
pub fn try_extract(html: &str, url: &str) -> Option<ReadabilityResult> {
    let mut r = Readability::new(html, Some(url), Some(Config::default())).ok()?;
    let article = r.parse().ok()?;
    let text_len = article.text_content.trim().chars().count();
    if text_len <= MIN_CONTENT_LENGTH {
        return None;
    }
    let density = text_len as f64 / html.chars().count().max(1) as f64;
    if density < MIN_CONTENT_DENSITY {
        return None;
    }
    Some(ReadabilityResult {
        title: article.title.to_string(),
        content_html: article.content.to_string(),
    })
}
