# Linux build, test, lint, and DHAT profiling container for the full Blitz workspace.
# Usage from macOS:
#   docker compose run --rm test
#   docker compose run --rm lint
#   docker compose run --rm dhat

FROM rust:1.92-bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    clang \
    libclang-dev \
    cmake \
    curl \
    libx11-dev \
    libxcb1-dev \
    libxcb-render0-dev \
    libxcb-shape0-dev \
    libxcb-xfixes0-dev \
    libxkbcommon-dev \
    libwayland-dev \
    libfontconfig1-dev \
    libfreetype6-dev \
    libdbus-1-dev \
    libatk1.0-dev \
    libegl1-mesa-dev \
    libgl1-mesa-dev \
    libasound2-dev \
    fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*

RUN rustup component add rustfmt clippy

WORKDIR /workspace

CMD ["cargo", "test", "--workspace", "--all-features"]
