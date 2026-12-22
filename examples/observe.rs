//! For `training/train.py`: what the model sees of many pages.
//!
//! `observe rows LIST OUT` writes the features and labels of every Block,
//! `observe markdown LIST OUT` the Markdown of every page. A line of LIST is the
//! path of the HTML, the path of the reference text and the URL, between tabs.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

use rayon::prelude::*;

fn read(path: &str) -> String {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    String::from_utf8_lossy(&bytes).into_owned()
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, list, out] = &args[..] else {
        panic!("usage: observe rows|markdown LIST OUT");
    };
    let list = read(list);
    let pages: Vec<Vec<&str>> = list.lines().map(|l| l.split('\t').collect()).collect();
    rayon::ThreadPoolBuilder::new()
        .stack_size(64 << 20)
        .num_threads(std::env::var("JOBS").map_or(12, |jobs| jobs.parse().expect("JOBS")))
        .build_global()
        .expect("one thread pool");

    if mode == "markdown" {
        fs::create_dir_all(out)?;
        return pages.par_iter().enumerate().try_for_each(|(at, page)| {
            let html = read(page[0]);
            let extract = || smolextract::extract(&html, page[2], None);
            let kept = catch_unwind(AssertUnwindSafe(extract)).ok().flatten();
            fs::write(
                format!("{out}/{at}.md"),
                kept.map_or(String::new(), |page| page.markdown),
            )
        });
    }

    assert_eq!(mode, "rows");
    let seen: Vec<_> = pages
        .par_iter()
        .map(|page| {
            let (html, reference) = (read(page[0]), read(page[1]));
            let observe = || smolextract::observe(&html, page[2], &reference);
            catch_unwind(AssertUnwindSafe(observe)).ok().flatten()
        })
        .collect();
    let mut rows = BufWriter::new(File::create(format!("{out}.rows"))?);
    // Four `f32` for each Block: words, reference, current, score.
    let mut blocks = BufWriter::new(File::create(format!("{out}.blocks"))?);
    let mut counts = BufWriter::new(File::create(format!("{out}.counts"))?);
    for page in seen {
        let Some(page) = page else {
            writeln!(counts, "0")?;
            continue;
        };
        writeln!(counts, "{}", page.rows.len())?;
        for (at, row) in page.rows.iter().enumerate() {
            for value in row {
                rows.write_all(&value.to_le_bytes())?;
            }
            let current = f32::from(u8::from(page.current[at]));
            let known = [page.words[at] as f32, page.reference[at] as f32, current];
            for value in known.into_iter().chain([page.scores[at]]) {
                blocks.write_all(&value.to_le_bytes())?;
            }
        }
    }
    Ok(())
}
