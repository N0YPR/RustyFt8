# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The CI build image: a Rust toolchain plus the native libraries this workspace
# needs. Built and cached by .github/workflows/ci.yml, which tags it by a hash
# of this file, so editing it triggers one rebuild and is cached thereafter.
#
# This image is for CI only: it installs no editor or developer tooling.
# Nothing here is needed to build RustyFT8 locally; a normal `cargo build` on a
# machine with a Rust toolchain is enough.

# Pinned so CI is reproducible: the image is tagged by a hash of this file, so
# a floating tag would leave CI on a stale toolchain while the tag stayed put.
# Keep this in step with the toolchain used for development.
ARG RUST_VERSION=1.100.0

FROM rust:${RUST_VERSION}-trixie AS ci

# Native build dependencies:
# - pkg-config: how the -sys crates locate the libraries below
# - libasound2-dev: ALSA headers, required by cpal for the `soundcard` feature
#   of rustyft8-server (on by default), which captures live audio on Linux
# - libssl-dev, libclang-dev: common native deps (OpenSSL / bindgen)
# - cmake, build-essential: native builds
RUN apt-get update && export DEBIAN_FRONTEND=noninteractive \
    && apt-get -y install --no-install-recommends \
       build-essential \
       pkg-config \
       cmake \
       ca-certificates \
       libssl-dev \
       libclang-dev \
       libasound2-dev \
    && apt-get clean && rm -rf /var/lib/apt/lists/*

RUN rustup component add rustfmt clippy \
    && rustc --version \
    && cargo --version
