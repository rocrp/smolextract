# Training the model

The model is 900 boosted decision trees, the mean of three fits, that say for each Block whether to keep it. Rust computes what they see (`src/model/features.rs`, `src/model/page.rs`) and evaluates them (`src/model/trees.rs`); Python only trains. Change the features and you must run `fit` again.

```sh
uvx --from huggingface_hub hf download opendatalab/WebMainBench webmainbench.jsonl --repo-type dataset --local-dir DATA
git clone --depth 1 https://github.com/Murrough-Foley/web-content-extraction-benchmark WCXB

uv run training/train.py prepare --webmainbench DATA/webmainbench.jsonl --wcxb WCXB
uv run training/train.py fit
uv run training/train.py judge
```

- `prepare` splits by domain: half of WebMainBench and all of WCXB's test part are for acceptance. No page of their domains is trained on. `--keep-out FILE` keeps out more domains, for pages of your own that you judge by.
- `fit` picks the threshold by cross-validation on the development pages and writes `src/model/blocks.bin`. It also checks that Rust and Python decide alike. It takes about seven minutes on 16 threads.
- `judge` scores the Markdown on the acceptance pages. Decide everything on the development pages first: a choice made by looking at these scores makes them worthless.

The built-in model was trained with a private `--keep-out` list, so yours will differ a little.

More pages of the same kind will not help much: training on four times as many raised the cross-validated F1 from 0.862 to 0.872. Leaving out doubtful labels did not help. Adding 1,819 pages from everyday use, labelled by a language model, raised F1 by 0.005 on pages of that sort and lowered it by up to 0.01 on WCXB, so they are not part of the training data. With the features that tell [pages of entries](../docs/adr/20261228-tell-a-page-of-entries-from-an-article.md) both effects are smaller.
