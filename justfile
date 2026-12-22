# List the recipes
default:
    @just --list

# Format, lint and test
check:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test

# Show what is kept of one page: `just extract page.html --url URL --blocks`
extract *args:
    cargo run --release --quiet -- {{args}}
