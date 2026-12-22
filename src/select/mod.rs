//! Which Selector to believe. The four Candidates are compared as Markdown;
//! that Markdown is only evidence of what each one selected.
//!
//! Precision comes first: a `trafilatura` body stays unless another Candidate
//! proves that it holds more of the same content. The whole `<body>` is the
//! last resort.

use std::cell::OnceCell;

use trafilatura::Metadata;

use crate::markdown;
use crate::repair;

mod proof;
mod readability;
pub(crate) mod semantic;
#[cfg(test)]
mod tests;
mod trafilatura_run;

pub(crate) const MIN_CONTENT_LENGTH: usize = 50;
pub(crate) const MIN_CONTENT_DENSITY: f64 = 0.003;
const READABILITY_UPGRADE_MAX_RATIO: f64 = 1.5;

/// What decided which Blocks are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selector {
    TrafilaturaPrecision,
    TrafilaturaRecall,
    Readability,
    /// The page's `<main>`, `<article>` or `[role="main"]`.
    Semantic,
    /// The whole page: no Selector recognised its Main Content.
    BodyFallback,
}

impl Selector {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TrafilaturaPrecision => "trafilatura_precision",
            Self::TrafilaturaRecall => "trafilatura_recall",
            Self::Readability => "readability",
            Self::Semantic => "semantic",
            Self::BodyFallback => "body_fallback",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub selector: Selector,
    pub title: String,
    /// The Selector's own Markdown: evidence for the contest and Alignment.
    pub evidence: String,
    /// The same with every image it found. Alt texts count as content only
    /// when recall challenges precision.
    illustrated: String,
    pub metadata: Option<Metadata>,
}

impl Candidate {
    fn new(selector: Selector, title: String, content: &str, metadata: Option<Metadata>) -> Self {
        let evidence = match selector {
            Selector::Semantic => markdown::remove_decorative_images(content, &title),
            _ => markdown::remove_images(content),
        };
        Self {
            selector,
            title,
            evidence,
            illustrated: content.to_string(),
            metadata,
        }
    }
}

pub(crate) struct Choice {
    pub chosen: Candidate,
    /// The evidence of precision, recall, readability and semantic, where they
    /// found content.
    pub evidence: [Option<String>; 4],
}

/// Settle on one Candidate for the repaired page, or none if it has no content.
/// `title` is the page's title where the caller knows it; without one each
/// Selector goes by the title it reads.
pub(crate) fn choose(html: &str, url: &str, title: Option<&str>) -> Option<Choice> {
    let contest = Contest::new(html, url, title);
    let mut chosen = contest.run()?;
    if let Some(title) = title {
        chosen.title = title.to_string();
    }
    let candidates = [
        contest.precision(),
        contest.recall(),
        contest.readability(),
        contest.semantic(),
    ];
    let evidence = candidates.map(|candidate| Some(candidate?.evidence));
    Some(Choice { chosen, evidence })
}

struct ReadabilityRun {
    title: String,
    markdown: String,
}

struct Contest<'a> {
    html: &'a str,
    url: &'a str,
    title: Option<&'a str>,
    // Each is slow and asked for more than once.
    precision: OnceCell<Option<Candidate>>,
    recall: OnceCell<Option<Candidate>>,
    readability: OnceCell<Option<ReadabilityRun>>,
    semantic: OnceCell<Option<Candidate>>,
}

impl<'a> Contest<'a> {
    fn new(html: &'a str, url: &'a str, title: Option<&'a str>) -> Self {
        Self {
            html,
            url,
            title,
            precision: OnceCell::new(),
            recall: OnceCell::new(),
            readability: OnceCell::new(),
            semantic: OnceCell::new(),
        }
    }

    fn run(&self) -> Option<Candidate> {
        let semantic = self.semantic();
        if let Some(mut incumbent) = self.trafilatura(semantic.as_ref()) {
            if let Some(candidate) = semantic.as_ref()
                && proof::should_adopt_semantic(
                    &incumbent.title,
                    &incumbent.evidence,
                    &candidate.title,
                    &candidate.evidence,
                )
            {
                tracing::debug!(url = self.url, "semantic challenger adopted");
                incumbent = candidate.clone();
            }
            if let Some(candidate) = self.fuller(&incumbent, semantic.as_ref()) {
                tracing::debug!(
                    url = self.url,
                    selector = candidate.selector.as_str(),
                    "candidate restoring missing structure adopted"
                );
                incumbent = candidate;
            }
            return Some(self.with_quote_tails(incumbent));
        }
        if let Some(candidate) = semantic {
            return Some(self.with_quote_tails(candidate));
        }
        self.readability().or_else(|| self.whole_body())
    }

    fn title_or(&self, own: &str) -> String {
        self.title.unwrap_or(own).to_string()
    }

    /// Precision, with recall as challenger when the audit finds content
    /// precision left out (a blockquote's tail, or prose the semantic walker
    /// holds); recall alone when precision yields nothing.
    fn trafilatura(&self, semantic: Option<&Candidate>) -> Option<Candidate> {
        let Some(precision) = self.precision() else {
            tracing::debug!(url = self.url, "precision extraction unavailable");
            let recall = self.recall()?;
            let structured_peer = semantic.cloned().or_else(|| self.readability());
            if structured_peer.is_some_and(|peer| {
                !markdown::preserves_blocks(&peer.evidence, &recall.illustrated)
            }) {
                tracing::debug!(
                    url = self.url,
                    "recall baseline flattened structured blocks; deferring"
                );
                return None;
            }
            return Some(recall);
        };
        let evidence = &precision.evidence;
        let needs_recall = !repair::missing_substantial_blockquote_tails(self.html, evidence)
            .is_empty()
            || semantic.is_some_and(|candidate| {
                proof::indicates_missing_content(evidence, &candidate.evidence)
            });
        if needs_recall
            && let Some(recall) = self.recall()
            && proof::should_adopt_recall(
                &precision.title,
                evidence,
                &recall.title,
                &recall.illustrated,
            )
        {
            tracing::debug!(url = self.url, "recall challenger adopted");
            return Some(recall);
        }
        Some(precision)
    }

    fn run_trafilatura(&self, selector: Selector) -> Option<Candidate> {
        let favor_precision = selector == Selector::TrafilaturaPrecision;
        let run = trafilatura_run::try_extract(self.html, self.url, favor_precision)?;
        let title = self.title_or(&run.metadata.title);
        let content = self.to_markdown(&run.content_html);
        let content = markdown::normalize_headings(&content, Some(&title));
        Some(Candidate::new(
            selector,
            title,
            &content,
            Some(run.metadata),
        ))
    }

    fn precision(&self) -> Option<Candidate> {
        self.precision
            .get_or_init(|| self.run_trafilatura(Selector::TrafilaturaPrecision))
            .clone()
    }

    fn recall(&self) -> Option<Candidate> {
        self.recall
            .get_or_init(|| self.run_trafilatura(Selector::TrafilaturaRecall))
            .clone()
    }

    /// The candidate that holds all of the incumbent plus code, tables or
    /// sections it left out, if any. The incumbent keeps its title.
    fn fuller(&self, incumbent: &Candidate, semantic: Option<&Candidate>) -> Option<Candidate> {
        let restores = |candidate: &Candidate| {
            proof::restores_structure(&incumbent.evidence, &candidate.evidence)
        };
        let mut fuller = self
            .readability()
            .filter(restores)
            .or_else(|| semantic.cloned().filter(restores))
            .or_else(|| self.recall().filter(restores))?;
        fuller.title = incumbent.title.clone();
        fuller.metadata = incumbent.metadata.clone();
        Some(fuller)
    }

    fn run_readability(&self) -> Option<&ReadabilityRun> {
        self.readability
            .get_or_init(|| {
                let run = readability::try_extract(self.html, self.url)?;
                Some(ReadabilityRun {
                    title: run.title,
                    markdown: self.to_markdown(&run.content_html),
                })
            })
            .as_ref()
    }

    fn readability(&self) -> Option<Candidate> {
        let run = self.run_readability()?;
        let title = self.title_or(&run.title);
        let content = markdown::normalize_headings(&run.markdown, Some(&title));
        (!content.is_empty()).then(|| Candidate::new(Selector::Readability, title, &content, None))
    }

    fn semantic(&self) -> Option<Candidate> {
        self.semantic
            .get_or_init(|| {
                let (title, content) = semantic::semantic_extract(self.html, self.url, self.title)?;
                Some(Candidate::new(Selector::Semantic, title, &content, None))
            })
            .clone()
    }

    fn whole_body(&self) -> Option<Candidate> {
        let (own_title, content) = semantic::bs4_extract(self.html, self.url, true);
        let title = self.title_or(&own_title);
        let content = markdown::normalize_headings(&content, Some(&title));
        (!content.is_empty()).then(|| Candidate::new(Selector::BodyFallback, title, &content, None))
    }

    /// Prefer readability when it is the same text plus what stood right after
    /// a blockquote, which the incumbent lost.
    fn with_quote_tails(&self, mut incumbent: Candidate) -> Candidate {
        let missing = repair::missing_substantial_blockquote_tails(self.html, &incumbent.evidence);
        if !missing.is_empty()
            && let Some(evidence) = self.recovered_tails(&incumbent, &missing)
        {
            incumbent.evidence = markdown::normalize_headings(&evidence, Some(&incumbent.title));
            incumbent.selector = Selector::Readability;
        }
        incumbent
    }

    fn recovered_tails(&self, incumbent: &Candidate, missing: &[String]) -> Option<String> {
        let (title, baseline) = (&incumbent.title, &incumbent.evidence);
        if markdown::meaningful_image_count(baseline, title) > 0
            || baseline.contains("| ---")
            || baseline.contains("```")
        {
            return None;
        }
        let candidate = markdown::remove_images(&self.run_readability()?.markdown);
        let baseline = markdown::remove_decorative_images(baseline, title);
        let baseline_length = repair::searchable_text(&baseline).chars().count();
        let candidate_text = repair::searchable_text(&candidate);
        let recovers = !candidate.is_empty()
            && baseline_length > 0
            && proof::should_adopt_recall(title, &baseline, title, &candidate)
            && candidate_text.chars().count() as f64
                <= baseline_length as f64 * READABILITY_UPGRADE_MAX_RATIO
            && missing.iter().all(|tail| candidate_text.contains(tail));
        recovers.then_some(candidate)
    }

    fn to_markdown(&self, html: &str) -> String {
        markdown::resolve_md_image_urls(&markdown::html_to_markdown(html), self.url)
    }
}
