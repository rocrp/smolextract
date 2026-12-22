//! Debug CLI: what `smolextract` keeps of one page.

use std::io::Read;
use std::process::ExitCode;

const USAGE: &str = "\
usage: smolextract [--url URL] [--title TITLE] [--blocks | --evidence] [FILE]

Reads HTML from FILE, or from standard input, and prints its main content as
Markdown. The Selector that was chosen is named on standard error.

  --url URL      where the page came from; relative links are resolved against it
  --title TITLE  the page's title, if known; a heading repeating it is left out
  --blocks       print the kept Blocks instead, one per line: element, tab, text
  --evidence     print the chosen Selector's own Markdown instead";

fn main() -> ExitCode {
    match run() {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<String, String> {
    let (mut url, mut title, mut file) = (None, None, None);
    let (mut blocks, mut evidence) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(USAGE.into()),
            "--url" => url = Some(value()?),
            "--title" => title = Some(value()?),
            "--blocks" => blocks = true,
            "--evidence" => evidence = true,
            _ if arg.starts_with('-') || file.is_some() => {
                return Err(format!("unexpected argument {arg}\n\n{USAGE}"));
            }
            _ => file = Some(arg),
        }
    }
    if blocks && evidence {
        return Err("--blocks and --evidence exclude each other".into());
    }
    let html = match &file {
        Some(path) => std::fs::read(path).map_err(|error| format!("{path}: {error}"))?,
        None => {
            let mut html = Vec::new();
            std::io::stdin()
                .read_to_end(&mut html)
                .map_err(|error| format!("standard input: {error}"))?;
            html
        }
    };
    let html = String::from_utf8(html).map_err(|_| "the page is not UTF-8")?;

    let url = url.unwrap_or_default();
    let page = smolextract::extract(&html, &url, title.as_deref())
        .ok_or("the page holds no text to keep")?;
    eprintln!(
        "selector: {}, title: {}",
        page.selector.as_str(),
        page.title
    );
    Ok(if evidence {
        page.evidence
    } else if blocks {
        let line = |block: &smolextract::Block| {
            format!("{}\t{}", block.tag, block.text.replace('\n', "\\n"))
        };
        page.blocks.iter().map(line).collect::<Vec<_>>().join("\n")
    } else {
        page.markdown
    })
}
