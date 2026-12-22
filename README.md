# smolextract

Turns a fetched web page into the Markdown of its main content.

```rust
let page = smolextract::extract(html, url, Some(title)).ok_or("no content")?;
println!("{}", page.markdown); // page.blocks, page.selector
```

A Selector decides which Blocks of the page to keep; the Markdown is always rendered from the page's own markup. [GLOSSARY.md](GLOSSARY.md) defines the terms and [docs/adr](docs/adr) holds the decisions. `html_to_markdown` is the converter alone, for HTML that is content already.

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

If the output is wrong, `--evidence` tells whether the Selector chose badly or Alignment and Rendering did.

## Results

Mean scores on [WCXB](https://github.com/Murrough-Foley/web-content-extraction-benchmark), measured on 2026-12-22. The baseline picks content the same way but converts the HTML that `trafilatura` rebuilds, as described in [the rendering decision](docs/adr/20261222-render-markdown-from-the-source-dom.md).

| pages | n | recall | precision | F1 |
|---|---|---|---|---|
| dev, baseline | 1476 | 0.900 | 0.827 | 0.829 |
| dev, smolextract | 1476 | 0.912 | 0.834 | 0.840 |
| test, baseline | 505 | 0.911 | 0.859 | 0.854 |
| test, smolextract | 505 | 0.918 | 0.862 | 0.860 |

The evaluation runs inside a private project and is not in this repository. WCXB is by Murrough Foley, licensed CC BY 4.0.

## Known limits

- Text that a page repeats can be matched to the wrong copy, such as one in a sidebar.
- A leading heading is left out as the title only when it equals the title. A title with the site's name after it is not recognised.

## License

[MIT](LICENSE)
