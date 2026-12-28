# /// script
# requires-python = ">=3.13"
# dependencies = ["numpy==2.4.1", "scikit-learn==1.8.0"]
# ///
"""Train and judge the model that chooses Blocks. See README.md.

train.py prepare   split the data sets into development and acceptance pages
train.py fit       cross-validate, then write src/model/blocks.bin
train.py judge     score the library's Markdown on the acceptance pages
"""

import argparse
import ast
import collections
import concurrent.futures
import gzip
import hashlib
import html.parser
import json
import os
import pathlib
import re
import struct
import subprocess
import urllib.parse

# More threads than this only wait for each other.
os.environ.setdefault("OMP_NUM_THREADS", "8")

import numpy as np
from sklearn.ensemble import HistGradientBoostingClassifier

ROOT = pathlib.Path(__file__).parent.parent
MODEL = ROOT / "src/model/blocks.bin"
FOLDS = 4
SETTINGS = {"max_iter": 300, "max_leaf_nodes": 31, "learning_rate": 0.08, "min_samples_leaf": 50, "max_features": 0.5}
# Which pages of entries one fit gets right is partly luck, so several are averaged.
SEEDS = range(3)
LEAF = 255


# --- pages ---------------------------------------------------------------


class Text(html.parser.HTMLParser):
    """The text of annotated HTML, with a space at the edge of each block."""

    HIDDEN = ("script", "style", "svg")
    BREAKS = tuple(re.findall(r"\w+", "p li div td th tr br ul ol h1 h2 h3 h4 h5 dt dd pre table section"))

    def __init__(self, source: str):
        super().__init__()
        self.parts, self.hidden = [], 0
        self.feed(source)

    def handle_starttag(self, tag, attrs):
        self.hidden += tag in self.HIDDEN
        if tag in self.BREAKS:
            self.parts.append(" ")

    def handle_endtag(self, tag):
        if tag in self.HIDDEN:
            self.hidden = max(0, self.hidden - 1)
        if tag in self.BREAKS:
            self.parts.append(" ")

    def handle_data(self, data):
        if not self.hidden:
            self.parts.append(data)


def unannotated(source: str) -> str:
    """A WebMainBench page without what the annotation tool left in it."""
    source = re.sub(r'<style id="cc-extraStyle".*?</style>', "", source, flags=re.S)
    source = re.sub(r"</?marked-(?:text|tail)\b[^>]*>", "", source)
    return re.sub(r'\s(?:cc-select|data-anno-uid|_item_id)="[^"]*"', "", source)


def webmainbench_page(line: str) -> tuple[dict, str, str]:
    page = json.loads(line)
    meta = page["meta"] if isinstance(page["meta"], dict) else ast.literal_eval(page["meta"])
    reference = "".join(Text(unannotated(page["main_html"])).parts)
    cjk = len(re.findall(r"[\u3040-\u30ff\u4e00-\u9fff]", reference)) / max(1, len(reference))
    kind = "Chinese, Japanese" if cjk > 0.15 else meta["style"]
    return {"set": "webmainbench", "kind": kind, "url": page["url"]}, unannotated(page["html"]), reference


def wcxb_page(label: pathlib.Path) -> tuple[dict, str, str]:
    page, part = json.loads(label.read_text()), label.parent.parent
    source = gzip.decompress((part / "html" / f"{label.stem}.html.gz").read_bytes()).decode("utf-8", "replace")
    about = {
        "set": f"wcxb {part.name}",
        "kind": page["_internal"]["page_type"]["primary"],
        "url": page.get("url") or "",
    }
    return about, source, page["ground_truth"].get("main_content") or ""


def domain(url: str) -> str:
    parts = (urllib.parse.urlsplit(url).hostname or url).removeprefix("www.").split(".")
    second_level = len(parts) > 2 and len(parts[-1]) == 2 and len(parts[-2]) <= 3
    return ".".join(parts[-3 if second_level else -2 :])


def number(domain: str) -> int:
    return int(hashlib.sha256(domain.encode()).hexdigest(), 16)


def prepare(args) -> None:
    pages = args.work / "pages"
    pages.mkdir(parents=True, exist_ok=True)
    about = []
    labels = sorted(args.wcxb.glob("*/ground-truth/*.json"))
    with args.webmainbench.open() as lines, concurrent.futures.ProcessPoolExecutor() as pool:
        for read in (pool.map(webmainbench_page, lines, chunksize=16), pool.map(wcxb_page, labels, chunksize=16)):
            for page, source, reference in read:
                if not words(reference):
                    continue
                name = pages / str(len(about))
                name.with_suffix(".html").write_text(source)
                name.with_suffix(".txt").write_text(reference)
                about.append(page | {"path": str(name), "domain": domain(page["url"])})
    for page in about:
        accept = page["set"] == "wcxb test" or (page["set"] == "webmainbench" and number(page["domain"]) % 2)
        page["part"] = "accept" if accept else "develop"
    kept_out = {page["domain"] for page in about if page["part"] == "accept"}
    if args.keep_out:
        kept_out |= {domain(line) for line in args.keep_out.read_text().split()}
    for page in about:
        # Without a URL a page could be from any domain.
        if page["part"] == "develop" and (not page["domain"] or page["domain"] in kept_out):
            page["part"] = "unused"
    (args.work / "pages.json").write_text(json.dumps(about))
    print(collections.Counter((page["set"], page["part"]) for page in about))


def pages_of(args, part: str) -> list[dict]:
    return [page for page in json.loads((args.work / "pages.json").read_text()) if page["part"] == part]


def observe(args, mode: str, pages: list[dict]) -> pathlib.Path:
    listing, out = args.work / f"{mode}.tsv", args.work / mode
    listing.write_text("\n".join(f"{page['path']}.html\t{page['path']}.txt\t{page['url']}" for page in pages))
    cargo = ["cargo", "run", "--release", "--quiet", "--features", "training", "--example", "observe", "--"]
    subprocess.run([*cargo, mode, listing, out], cwd=ROOT, check=True)
    return out


# --- training ------------------------------------------------------------


class Blocks:
    def __init__(self, args, pages: list[dict]):
        out = observe(args, "rows", pages)
        counts = np.loadtxt(f"{out}.counts", dtype=int)
        table = np.fromfile(f"{out}.blocks", np.float32).reshape(-1, 4)
        self.rows = np.fromfile(f"{out}.rows", np.float32).reshape(len(table), -1)
        self.words, self.wanted, self.current = table[:, 0].astype(float), table[:, 1] >= 0.5, table[:, 2] > 0
        self.scores = table[:, 3]
        self.pages, self.page = len(pages), np.repeat(np.arange(len(pages)), counts)
        self.fold = np.array([number(page["domain"]) // 2 % FOLDS for page in pages])[self.page]
        # Every page counts the same; in it, longer Blocks count more.
        weight = np.log1p(self.words)
        self.weight = weight / np.maximum(self.sum(weight), 1)[self.page] * 1000

    def sum(self, values):
        return np.bincount(self.page, values, self.pages)

    def score(self, kept) -> tuple[float, float, float]:
        shared, got, want = (self.sum(self.words * s) for s in (kept & self.wanted, kept, self.wanted))
        some = want > 0
        recall = shared[some] / want[some]
        f1 = 2 * shared[some] / (got + want)[some]
        return f1.mean(), recall.mean(), (recall < 0.5).mean()


def train(blocks: Blocks, use) -> list[HistGradientBoostingClassifier]:
    rows, wanted, weight = blocks.rows[use], blocks.wanted[use], blocks.weight[use]
    models = [HistGradientBoostingClassifier(**SETTINGS, random_state=seed) for seed in SEEDS]
    return [model.fit(rows, wanted, sample_weight=weight) for model in models]


def predict(models: list[HistGradientBoostingClassifier], rows) -> np.ndarray:
    """The log-odds that a Block is Main Content."""
    return np.mean([model.decision_function(rows) for model in models], axis=0)


def odds(threshold: float) -> float:
    return np.log(threshold / (1 - threshold))


def write(models: list[HistGradientBoostingClassifier], threshold: float) -> None:
    """The format is described in src/model/trees.rs. Above 0 means keep."""
    start = np.mean([model._baseline_prediction.item() for model in models]) - odds(threshold)
    trees = [stage[0].nodes for model in models for stage in model._predictors]
    out = struct.pack("<HHf", models[0].n_features_in_, len(trees), start)
    for nodes in trees:
        out += struct.pack("<B", len(nodes))
        for node in nodes:
            if node["is_leaf"]:
                out += struct.pack("<BBBf", LEAF, 0, 0, node["value"] / len(models))
            else:
                # Down, so that no f32 above the threshold goes left.
                limit = np.float32(node["num_threshold"])
                if limit > node["num_threshold"]:
                    limit = np.nextafter(limit, np.float32(-np.inf))
                out += struct.pack("<BBBf", node["feature_idx"], node["left"], node["right"], limit)
    MODEL.write_bytes(out)


def fit(args) -> None:
    pages = pages_of(args, "develop")
    blocks = Blocks(args, pages)
    likely = np.zeros(len(blocks.page))
    for fold in range(FOLDS):
        held = blocks.fold == fold
        likely[held] = predict(train(blocks, ~held), blocks.rows[held])
    thresholds = [round(at, 2) for at in np.arange(0.2, 0.61, 0.05)]
    threshold = max(thresholds, key=lambda at: blocks.score(likely >= odds(at))[0])
    print(f"{len(pages)} pages, {len(likely)} Blocks, {blocks.rows.shape[1]} features; threshold {threshold}")
    for name, kept in (("without the model", blocks.current), ("cross-validated", likely >= odds(threshold))):
        print("{}: F1 {:.4f}, recall {:.4f}, recall below 0.5 on {:.1%}".format(name, *blocks.score(kept)))

    models = train(blocks, np.ones(len(likely), bool))
    write(models, threshold)
    sure = predict(models, blocks.rows) >= odds(threshold)
    differs = (Blocks(args, pages).scores > 0) != sure
    print(f"{MODEL.name}: {MODEL.stat().st_size} bytes; Rust decides differently on {differs.sum()} Blocks")


# --- judging -------------------------------------------------------------

LINK = re.compile(r"\[((?:[^\[\]\\\n]|\\.)*+)\]\((?:[^()\s]++|\([^()\n]*+\))*+(?: \"[^\"\n]*+\")?\)")


def visible(markdown: str) -> str:
    """Markdown as the text a reader sees: no images, link targets or escapes."""
    text = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", markdown)
    for _ in range(2):
        text = LINK.sub(r"\1", text)
    return text.replace("<br>", "  ").replace("\\", "")


def words(text: str) -> list[str]:
    """ASCII words, and every other letter alone: CJK has no word spaces."""
    return re.findall(r"[a-z0-9]+|[^\W_a-z0-9]", text.lower())


def score(paths: tuple[pathlib.Path, str]) -> tuple[float, float, float]:
    """Recall, precision and F1 on bags of words, as WCXB scores them."""
    got = collections.Counter(words(visible(paths[0].read_text())))
    want = collections.Counter(words(pathlib.Path(f"{paths[1]}.txt").read_text()))
    shared = (got & want).total()
    return shared / want.total(), shared / max(1, got.total()), 2 * shared / (got.total() + want.total())


def judge(args) -> None:
    pages = pages_of(args, "accept")
    out = observe(args, "markdown", pages)
    with concurrent.futures.ProcessPoolExecutor() as pool:
        jobs = [(out / f"{at}.md", page["path"]) for at, page in enumerate(pages)]
        scores = np.array(list(pool.map(score, jobs, chunksize=32)))
    groups = collections.defaultdict(list)
    for at, page in enumerate(pages):
        groups[page["set"]].append(at)
        groups[f"{page['set']}: {page['kind']}"].append(at)
    print("| pages | n | recall | precision | F1 | recall below 0.5 |\n|---|---|---|---|---|---|")
    for name, members in sorted(groups.items()):
        means = " | ".join(f"{mean:.3f}" for mean in scores[members].mean(0))
        print(f"| {name} | {len(members)} | {means} | {(scores[members, 0] < 0.5).mean():.1%} |")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=("prepare", "fit", "judge"))
    parser.add_argument("--work", type=pathlib.Path, default=ROOT / "target/training")
    parser.add_argument("--webmainbench", type=pathlib.Path, help="webmainbench.jsonl")
    parser.add_argument("--wcxb", type=pathlib.Path, help="a clone of the WCXB repository")
    parser.add_argument("--keep-out", type=pathlib.Path, help="URLs or domains never to train on, one per line")
    args = parser.parse_args()
    if args.step == "prepare" and not (args.webmainbench and args.wcxb):
        parser.error("prepare needs --webmainbench and --wcxb")
    args.work = args.work.resolve()
    {"prepare": prepare, "fit": fit, "judge": judge}[args.step](args)


if __name__ == "__main__":
    main()
