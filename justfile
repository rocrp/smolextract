# List the recipes
default:
    @just --list

# Format, lint and test
check:
    cargo fmt --check
    cargo clippy --all-targets --all-features -- -D warnings
    cargo test
    uvx ruff format --check training
    uvx ruff check training

# Show what is kept of one page: `just extract page.html --url URL --blocks`
extract *args:
    cargo run --release --quiet -- {{args}}
