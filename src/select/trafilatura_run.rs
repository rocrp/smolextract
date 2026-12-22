//! Primary extractor: the `trafilatura` crate (Rust port of Python
//! trafilatura). Runs precision/recall focus, applies the same content gates as
//! `_trafilatura_try`, and maps crate metadata to the localwebpy field names.
//! `extract()` is wrapped in `catch_unwind` — the crate is young, and a panic
//! must not sink the whole waterfall.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};

use trafilatura::{ExtractionFocus, Metadata, Options};

use super::{MIN_CONTENT_DENSITY, MIN_CONTENT_LENGTH};
use crate::repair;

/// A raw trafilatura candidate before finalization.
pub struct TrafResult {
    /// Article subtree as HTML (converted to Markdown downstream).
    pub content_html: String,
    pub metadata: Metadata,
}

/// Python parity target is `include_links=True` — but this crate's link
/// handling diverges: preserving `<a>` can collapse link-dense pages (HN-style
/// sample2 drops 6433 → 229 chars). So we run with links on AND off, and keep
/// the linked variant only when it retains most of the plain variant's text.
const LINKS_KEEP_RATIO: f64 = 0.95;

/// Run trafilatura with the given precision focus. Returns `None` when the crate
/// errors/panics or the result fails the content gates.
///
/// Options mirror `extract.py::_trafilatura_try` (`include_images=True`,
/// tables included, `no_fallback=False`), with the links divergence handled by
/// the dual-run described on [`LINKS_KEEP_RATIO`].
///
/// The recall run reads `<p>`-less markup with its leaf `<div>`s turned into
/// paragraphs: recall is the one focus whose baseline rescue can hand back the
/// whole body as a single line, and it only does so when the document has no
/// paragraphs to list instead. Precision never takes that path, so it sees
/// the markup as served.
pub fn try_extract(html: &str, url: &str, favor_precision: bool) -> Option<TrafResult> {
    let focus = if favor_precision {
        ExtractionFocus::FavorPrecision
    } else {
        ExtractionFocus::FavorRecall
    };
    let html: Cow<'_, str> = if favor_precision {
        Cow::Borrowed(html)
    } else {
        repair::paragraphize_leaf_divs(html)
    };
    let html = html.as_ref();
    let (marked, cell_links) = repair::mark_cell_links(html, url);
    let marked = repair::mark_list_markup(&marked);
    let base_opts = |links: bool| {
        let mut opts = Options::default()
            .with_focus(focus)
            .with_links(links)
            .with_images(true)
            .with_fallback(true);
        if let Ok(parsed) = url::Url::parse(url) {
            opts = opts.with_url(parsed);
        }
        opts
    };

    let plain = run_gated(&marked, &base_opts(false));
    let linked = run_gated(&marked, &base_opts(true));

    let extracted = match (linked, plain) {
        (Some(l), Some(p)) => {
            let l_len = l.content_text.chars().count() as f64;
            let p_len = p.content_text.chars().count() as f64;
            if l_len >= p_len * LINKS_KEEP_RATIO {
                l
            } else {
                tracing::debug!(
                    linked = l_len,
                    plain = p_len,
                    "links collapsed extraction; using plain variant"
                );
                p
            }
        }
        (Some(l), None) => l,
        (None, Some(p)) => p,
        (None, None) => return None,
    };

    let mut metadata = extracted.metadata;
    repair::drop_metadata_markers(&mut metadata);
    Some(TrafResult {
        content_html: restore_pre_blocks(
            &repair::restore_cell_links(
                &repair::restore_list_markup(&extracted.content_html),
                &cell_links,
            ),
            html,
        ),
        metadata,
    })
}

/// One crate run behind `catch_unwind` + the length/density gates.
fn run_gated(html: &str, opts: &Options) -> Option<trafilatura::ExtractResult> {
    let result = catch_unwind(AssertUnwindSafe(|| trafilatura::extract(html, opts)));
    let extracted = match result {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "trafilatura extract error");
            return None;
        }
        Err(_) => {
            tracing::warn!("trafilatura panicked; skipping this mode");
            return None;
        }
    };
    let text_len = extracted.content_text.trim().chars().count();
    if extracted.content_text.is_empty() || text_len <= MIN_CONTENT_LENGTH {
        return None;
    }
    let density =
        extracted.content_text.chars().count() as f64 / html.chars().count().max(1) as f64;
    if density < MIN_CONTENT_DENSITY {
        return None;
    }
    Some(extracted)
}

/// The crate rewrites `<pre><code>…</code></pre>` into nested `<code><code>`,
/// dropping the block wrapper. htmd then faithfully renders it as *inline*
/// code: the fence is gone and the block reads as one run-on line. Nested
/// `<code>` has no other meaning, so restoring the `<pre>` is unambiguous.
///
/// The crate also clears every attribute inside a code block, taking the
/// language class with it, so `source` is consulted to put it back.
pub(super) fn restore_pre_blocks(html: &str, source: &str) -> String {
    let restored = NESTED_CODE_RE.replace_all(html, "<pre><code>$1</code></pre>");
    crate::markdown::restore_fence_languages(&restored, source).into_owned()
}

regex!(
    NESTED_CODE_RE,
    r"(?s)<code[^>]*>\s*<code[^>]*>(.*?)</code>\s*</code>"
);
