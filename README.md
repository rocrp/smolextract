# smolextract

Turns a fetched web page into the Markdown of its main content.

```rust
let page = smolextract::extract(html, url, Some(title)).ok_or("no content")?;
println!("{}", page.markdown); // page.blocks, page.selector
```

Four Selectors propose which Blocks of the page to keep and a small built-in model settles it; the Markdown is always rendered from the page's own markup. [GLOSSARY.md](GLOSSARY.md) defines the terms and [docs/adr](docs/adr) holds the decisions. `html_to_markdown` is the converter alone, for HTML that is content already.

Fetching, site-specific readers and metadata are the caller's.

## Use it

```toml
smolextract = { git = "https://github.com/rocrp/smolextract", rev = "<commit>" }
```

## One page

```sh
just extract page.html --url https://example.com/a             # Markdown
just extract page.html --url https://example.com/a --blocks    # the kept Blocks
just extract page.html --url https://example.com/a --evidence  # the Selector's own text
```

If the output is wrong, compare `--evidence`, which the model started from, with `--blocks`, which it kept.

## Results

Mean scores on pages the model was not trained on, measured on 2026-12-28. *Before* is the same library without the model.

| pages | n | recall | F1 | recall below 0.5 |
|---|---|---|---|---|
| [WebMainBench](https://github.com/opendatalab/WebMainBench), before | 3708 | 0.882 | 0.818 | 8.7% |
| WebMainBench | 3708 | 0.943 | 0.871 | 2.8% |
| [WCXB](https://github.com/Murrough-Foley/web-content-extraction-benchmark) test, before | 505 | 0.905 | 0.862 | 7.3% |
| WCXB test | 505 | 0.971 | 0.899 | 1.6% |

[training](training/README.md) tells how to train the model and measure this again. It was trained on part of WebMainBench (Apache-2.0) and of WCXB (by Murrough Foley, CC BY 4.0).

## Known limits

- Text that a page repeats can be matched to the wrong copy, such as one in a sidebar.
- A leading heading is left out as the title only when it equals the title. A title with the site's name after it is not recognised.
- The model can be wrong in ways no rule explains. The remedy is more labelled pages, not an exception for one page.

## License

[MIT](LICENSE)
