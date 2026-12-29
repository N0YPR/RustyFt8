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

# Node.js builds the web UI (web/, Vite), which the server crate's build.rs runs and embeds.
# Pinned for the same reason, to the current LTS, from the official image on the same Debian
# release as the Rust image so the binary's libc matches. (Debian trixie's own nodejs is 20,
# which is past end of life.)
ARG NODE_VERSION=24.24.0

FROM node:${NODE_VERSION}-trixie-slim AS node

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

COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
    && node --version \
    && npm --version
