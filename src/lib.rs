//! Turns a fetched web page into the Markdown of its main content.
//!
//! Four Selectors each propose which Blocks of the page to keep. Whatever they
//! write is only matched back to the page, where a small model settles the
//! choice. The Markdown is always rendered from the page's own markup.
//! `GLOSSARY.md` defines the terms.
//!
//! ```
//! let html = "<title>Notes</title><nav>Home</nav><article><h1>Notes</h1>\
//!     <p>The recorder writes one file per page and closes it when the page is left.</p></article>";
//! let page = smolextract::extract(html, "https://example.com/notes", None).unwrap();
//! assert_eq!(
//!     page.markdown,
//!     "The recorder writes one file per page and closes it when the page is left."
//! );
//! ```

// Compile each static pattern once, on first use.
macro_rules! sel {
    ($name:ident, $css:expr) => {
        static $name: std::sync::LazyLock<scraper::Selector> = std::sync::LazyLock::new(|| {
            scraper::Selector::parse($css).expect(concat!("invalid selector ", stringify!($name)))
        });
    };
}

macro_rules! regex {
    ($name:ident, $pattern:expr $(,)?) => {
        static $name: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new($pattern).expect(concat!("invalid pattern ", stringify!($name)))
        });
    };
}

mod align;
mod markdown;
mod model;
mod render;
mod repair;
mod select;
mod selection;
mod source_dom;
mod text;

pub use markdown::{has_populated_table, html_to_markdown};
#[cfg(feature = "training")]
#[doc(hidden)]
pub use model::{Observation, observe};
pub use select::Selector;
/// localwebrs's tests of the semantic walker call it directly.
#[doc(hidden)]
pub use select::semantic::bs4_extract;
/// What `trafilatura` read about the page. Its dates and names are guesses.
pub use trafilatura::Metadata;

/// The Main Content of one page.
#[derive(Clone, Debug)]
pub struct Extraction {
    pub markdown: String,
    /// The Blocks the Markdown was rendered from, in document order.
    pub blocks: Vec<Block>,
    /// The Selector whose Candidate the model started from. `BodyFallback` means
    /// that none recognised the Main Content.
    pub selector: Selector,
    /// The title given to [`extract`], else the one the Selector read.
    pub title: String,
    /// How many images the Markdown shows.
    pub images: usize,
    /// Present when `trafilatura` ran for the chosen Selection.
    pub metadata: Option<Metadata>,
    /// That Selector's own Markdown, to tell what the model changed.
    pub evidence: String,
}

/// One kept Block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The name of its element, such as `p`, `h2`, `pre` or `table`.
    pub tag: String,
    pub text: String,
}

/// Extract the Main Content of `html`, which was fetched from `url`.
///
/// Pass the page's `title` if you know it: a leading heading that repeats it is
/// left out, and Candidates that disagree about it are not compared.
///
/// Returns `None` when the page holds no text to keep.
pub fn extract(html: &str, url: &str, title: Option<&str>) -> Option<Extraction> {
    let repaired = repair::repair(html);
    let select::Choice { chosen, evidence } = select::choose(&repaired, url, title)?;

    let doc = source_dom::parse(&repaired);
    let dom = source_dom::SourceDom::new(&doc);
    let current = selection::select(&dom, &chosen.evidence);
    let mut kept = model::select(&doc, &dom, &evidence, current, url);
    drop_title(&dom, &mut kept, &chosen.title);
    let images = match chosen.selector {
        Selector::BodyFallback => Default::default(),
        _ => select::semantic::content_images(&doc, &chosen.title),
    };
    let rendered = render::render(&dom, &kept, &images, url);
    let markdown = markdown::demote_headings(&rendered.markdown, &chosen.title);
    if markdown.is_empty() {
        return None;
    }
    let blocks = dom
        .texts(&kept)
        .into_iter()
        .map(|(block, text)| Block {
            tag: source_dom::element(&dom.blocks[block].node)
                .unwrap_or_default()
                .to_string(),
            text,
        })
        .collect();
    Some(Extraction {
        markdown,
        blocks,
        selector: chosen.selector,
        title: chosen.title,
        images: rendered.images,
        metadata: chosen.metadata,
        evidence: chosen.evidence,
    })
}

/// Leave out a leading `<h1>` that repeats the title, also when it is a link.
fn drop_title(dom: &source_dom::SourceDom, kept: &mut [bool], title: &str) {
    let Some(first) = kept.iter().position(|kept| *kept) else {
        return;
    };
    let words = |text: &str| {
        let text = text.to_lowercase();
        text.split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    if dom.blocks[first].kind == source_dom::Kind::Heading(1)
        && words(&dom.text(first)) == words(title)
    {
        kept[first] = false;
    }
}
