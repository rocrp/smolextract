# Align a Selector's text to Blocks instead of marking the page

Date: 2026-12-22
Status: Accepted

To learn which Blocks a third-party Selector kept, run it on the unmarked page and match the text it returns to the Source DOM. Do not put ids into its input. Terms are defined in [GLOSSARY.md](../../GLOSSARY.md).

## Alternatives

- **Ids in attributes.** `trafilatura` rebuilds paragraphs and list items without their attributes, so most ids are lost.
- **Ids as private-use characters in the text.** They survive, but they are input: output text changed on 23 of 213 pages in precision mode. No page there changed length by more than 10%, but earlier markers once cut the HTML Standard page from about 310,000 characters to 50,000.
- **Fork `trafilatura` to carry node ids.** Exact, but it covers one Selector and leaves us a fork of about 8,000 lines to maintain.

## Evidence

On pages where the marker characters left the output unchanged, Alignment and the markers agreed on about 98% of the selected text. Aligning took under 1 ms on the median page. It also worked on webxtract, which returns only plain text: 1 of 88 pages left more than 5% of its text unmatched.

## Consequences

- Finding out what a Selector chose cannot change what it chooses.
- Any Selector that returns text can be used, and human-reviewed text becomes a Reference Selection the same way.
- Text that a page repeats is ambiguous: Alignment can pick the wrong copy. An App Store review page matched only a third of what the markers showed.
- Revisit if repeated text causes visible errors that word order and position cannot settle.
