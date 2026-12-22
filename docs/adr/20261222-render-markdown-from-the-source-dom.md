# Choose blocks first, then render Markdown from the source DOM

Date: 2026-12-22
Status: Accepted

A Selector only decides which Blocks to keep. Markdown is always rendered from those Blocks in the Source DOM, never from the HTML a Selector returns. Terms are defined in [GLOSSARY.md](../../GLOSSARY.md).

## Context

localwebrs, the private web reader this library was split from, converted the HTML that `trafilatura` 0.6.1 rebuilds. That rebuild moves links inside list items, drops link targets in table cells and flattens code blocks. localwebrs hid those faults behind marker characters and repairs, and each new fault needed another one.

## Alternatives

- **Rewrite `trafilatura`.** The crate is already a Rust port. A faithful rewrite would keep the design that rebuilds HTML while selecting.
- **Keep repairing its HTML.** Works today, but the repairs also change what it selects.

## Evidence

The same Selections, rendered from the Source DOM with localwebrs's existing converter and none of its list or table markers, against the output of localwebrs `edad3a6` on 215 pages:

| | localwebrs | From the Source DOM |
|---|---|---|
| Five-word runs not found in the page | 7,821 | 1,239 |
| Links or bold glued to the text before | 95 | 9 |
| Links | 7,861 | 8,218 |
| Code blocks | 911 | 987 |

The first row ignores ordered-list numbers and backticks: Rendering restores numbers that the page's text does not contain, and would be charged for them.

Some pages got worse. On 10 pages, links that wrap whole blocks (cards) came out as 109 links broken across lines. One page lost its table. Both were fixed before the first release of this code.

## Consequences

- Selectors become interchangeable, and can be scored without looking at Markdown.
- Fetching, access barriers, site plugins, PDF and metadata (title, author, date) stay in localwebrs. Generic DOM repairs, the Selectors and Rendering live here.
- A Block is kept or dropped whole. Against WCXB's human-reviewed text the best possible Selection scores F1 0.985, so this costs little.
- Losing Main Content is worse than keeping some Chrome: the reader is an LLM that can skip a menu but cannot recover a missing paragraph.
