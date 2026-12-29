# Lightweight Linux build, test, lint, and DHAT profiling container for Blitz Core Backend.
# Usage from macOS:
#   docker compose run --rm test
#   docker compose run --rm lint
#   docker compose run --rm dhat

FROM rust:1.92-bookworm

# ALSA headers are needed to build voice input.
RUN apt-get update \
    && apt-get install -y --no-install-recommends libasound2-dev \
    && rm -rf /var/lib/apt/lists/*
RUN rustup component add rustfmt clippy

WORKDIR /workspace

CMD ["cargo", "test", "--workspace"]
