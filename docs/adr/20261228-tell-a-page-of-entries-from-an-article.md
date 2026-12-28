# Tell a page of entries from an article

Date: 2026-12-28
Status: Accepted

The model also sees the page as a whole, its address and the like-shaped elements around a Block. After it has judged each Block, a group of like-shaped Blocks that the rules' Selection holds stays unless the model is fairly sure against the group as a whole. Terms are defined in [GLOSSARY.md](../../GLOSSARY.md).

## Context

[The model](20261222-let-a-small-model-settle-the-selection.md) is good at articles but dropped Entries of home, product and listing pages: feature and quote cards, answers, archive entries. It doubted them only a little, one Block at a time, because related links under an article look the same.

## Alternatives

Compared by cross-validation on the development pages, with folds by domain.

- **A limit on how much the model may cut.** On the pages it hits, the cut is right about as often as wrong.
- **A lower threshold alone.** Drops fewer Entries, but keeps more Chrome on WebMainBench.
- **The group rule with the old features.** The same: WebMainBench pays for it (F1 -0.001).
- **A second model that decides per page between the two Selections**, or a second pass that sees the first one's scores. Neither was better than the group rule.
- **Training on pages from everyday use.** Raises F1 on such pages by 0.003 more, lowers it by about 0.001 on the public sets, and drops as many Entries.

## Evidence

On the acceptance pages F1 went from 0.868 to 0.871 on WebMainBench and from 0.894 to 0.899 on WCXB test, there mostly on listings and service pages. Pages that lose more than half of their Main Content went from 3.5% to 2.8% and from 2.2% to 1.6%.

One fit differs from the next in which pages of entries it gets right, by about as much as these features gain. So the model is now the mean of three fits.

## Consequences

- The model is 385 KB instead of 128 KB. It still needs no runtime.
- The address counts: the same markup can be judged differently under another path.
- Entries that the model is sure are Chrome, and those the rules missed, are still lost. So are groups of fewer than three.
- A related-links list that the rules kept is a little more likely to stay.
