# Lightweight Linux build, test, lint, and DHAT profiling container for Blitz Core Backend.
# Usage from macOS:
#   docker compose run --rm test
#   docker compose run --rm lint
#   docker compose run --rm dhat

FROM rust:1.92-bookworm

RUN rustup component add rustfmt clippy

WORKDIR /workspace

CMD ["cargo", "test", "--workspace"]
