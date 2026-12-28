# smolextract

Turns a fetched web page into the Markdown of its main content. It decides which parts of the page to keep, then writes those parts from the page's own markup.

## Language

**Source DOM**:
The page's parsed markup after generic repairs (formulas, `noscript`, orphan list items) and before anything is selected. Every **Block** belongs to it.
_Avoid_: original HTML (the bytes as fetched), cleaned HTML

**Block**:
The text a block-level element holds itself, without the text of block-level elements nested in it. A code block or a data table is one Block, whole.
_Avoid_: paragraph, node, segment

**Main Content**:
What a reader opened the page for, whatever kind of page it is: the article, the posts of a thread, the entries of a listing.
_Avoid_: article (one kind of page), body (an HTML element)

**Entry**:
One of several like-shaped parts that make up the **Main Content** of a home, product or listing page: a card, a quote, a question with its answer.
_Avoid_: item, teaser (often **Chrome**)

**Chrome**:
Everything on the page that is not **Main Content**: navigation, footers, related links, prompts to subscribe.
_Avoid_: boilerplate, noise, junk

**Selection**:
The set of **Blocks** kept for one page. A Block is in it or not, never in part.
_Avoid_: extraction (the whole process), result

**Selector**:
Anything that proposes a **Selection** for a page. What it writes as text or HTML is evidence of its choice, never output.
_Avoid_: extractor, CSS selector

**Candidate**:
The **Selection** one **Selector** proposes, before one is settled on for the page.
_Avoid_: variant, vote (one Candidate's say on one Block)

**Model**:
The **Selector** that settles the **Selection**. It judges each **Block** by the page's markup and by which **Candidates** hold it.
_Avoid_: classifier, vote

**Alignment**:
Finding the **Blocks** of the **Source DOM** that a **Selector**'s text came from, by matching the text.
_Avoid_: marking, numbering, tracing

**Rendering**:
Writing the **Selection** as Markdown from the **Source DOM**.
_Avoid_: conversion, serialization

**Reference Selection**:
The **Selection** a labeled page should get, from human-reviewed text or our own labels. Selectors are scored against it.
_Avoid_: ground truth, golden output (it says nothing about Markdown)
