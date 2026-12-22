# Let a small model settle the Selection

Date: 2026-12-22
Status: Accepted

The four Candidates and the rules that compare them stay, but a model of boosted decision trees has the last word on each Block. It sees the page's markup and which Candidates hold the Block. Terms are defined in [GLOSSARY.md](../../GLOSSARY.md).

## Context

Once Markdown was [rendered from the Source DOM](20261222-render-markdown-from-the-source-dom.md), most remaining errors were bad Selections. On 8.7% of the WebMainBench pages more than half of the Main Content was lost, most often replies in forums and code in documentation.

## Alternatives

- **More rules.** Keeping what two of the four Candidates agree on raised F1 on WCXB by 0.009 only, and made listings worse.
- **htmlsift**, a ready language model of 43 MB. It scored about the same as these trees (F1 0.867 on the acceptance half of WebMainBench, 0.868 on WCXB test), needs an inference runtime and returned nothing for 3 of 217 other pages.
- **The markup alone**, without the Candidates. Hardly better than the rules in a first trial on WCXB.

## Evidence

See the results in the [README](../../README.md#results). The model is 128 KB and needs no runtime.

Trees left out single steps of long specifications, which a reader cannot notice. So a Selection of 3,000 words or more that the model largely agrees with is only added to. On the development pages this changed the mean F1 by -0.0003 and raised recall on such pages from 0.975 to 0.987.

## Consequences

- All four Candidates are computed for every page, which adds a few milliseconds to the median and more to large pages.
- A wrong choice has no rule to point at. It is answered with labelled pages and a new training run, judged on pages held out by domain.
- A change to the features, the Candidates or how Blocks are cut needs a new training run.
- When the model would keep a tenth of the rules' Selection or less, that Selection stands: on the development pages such a cut was wrong about as often as right.
