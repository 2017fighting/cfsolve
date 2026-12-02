# syntax=docker/dockerfile:1.7
# Container image for cfsolve-server (ticket .scratch/cfsolve-server/issues/05-task-container-image.md).
#
# STATUS: pre-work for items 1-3 of ticket 05. Items 4 (config/env contract) and 6 (smoke
# against the real server) wait for tickets 04a / 08.
#
# `cfsolve-server` is the HTTP service (ticket 08, src/bin/cfsolve-server/). It needs the
# `server` feature, which `--features server` enables on top of the defaults; the binary's
# `required-features` in Cargo.toml refuses to build it otherwise.
ARG BIN=cfsolve-server

# ---------------------------------------------------------------------------
# Build stage.
#
# `rust:1.98.0-bookworm` carries the exact channel pinned in rust-toolchain.toml on Debian 12 /
# glibc 2.36, the same glibc the runtime stage uses (checked with `ldd --version` in both:
# 2.36-9+deb12u14), so the binary links against the runtime's libc with no sysroot tricks.
# Platforms: linux/amd64, arm64, arm, 386, ppc64le (docker manifest inspect, 2026-11-30).
#
# The image already ships gcc, g++, make, pkg-config, git, python3 and perl. We add exactly
# what is missing and why (every line read from vendor/btls-sys/build/main.rs):
#   cmake            - builds BoringSSL (cmake::Config; build/main.rs:211-213, 594-595). BoringSSL
#                      requires CMake >= 3.22 (deps/boringssl/CMakeLists.txt:15).
#   clang + libclang - bindgen 0.72 (Cargo.lock) generates the FFI bindings (build/main.rs:770-884).
#                      clang-sys dlopens libclang.so at BUILD time only; it is never linked into
#                      the binary and is absent from the runtime stage.
#   git (present)    - `git init` + `git apply` of the four patches in vendor/btls-sys/patches
#                      (build/main.rs:482-533). The BoringSSL source is vendored in-tree
#                      (vendor/btls-sys/deps/boringssl: 1435 tracked files, not a submodule), so
#                      `git submodule update` (build/main.rs:138-143) never runs and no network
#                      is needed for the BoringSSL sources.
#   Go is NOT needed: cmake/go.cmake makes it optional; only FIPS and the test targets need it.
#
# apt packages are deliberately NOT version-pinned (hadolint DL3008): they must track whatever
# the base tag ships, and the base tags are the reproducibility anchor (rust:1.98.0-bookworm,
# debian:bookworm-slim). Pin them when the deployer needs bit-reproducible images.
# ---------------------------------------------------------------------------
FROM rust:1.98.0-bookworm AS builder

ARG BIN
# crates.io mirror (sparse index). Same configuration as the per-machine .cargo/config.toml that
# .gitignore keeps out of the repository; written here so a clean checkout builds in one shot.
ARG CARGO_REGISTRY_MIRROR=sparse+https://rsproxy.cn/index/

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates \
      clang \
      libclang-dev \
      cmake \
 && rm -rf /var/lib/apt/lists/*

# The source replacement is only written when the mirror is NOT crates.io itself: cargo refuses
# two sources that resolve to the same registry ("source `mirror` defines source registry
# `crates-io`, but that source is already defined by `crates-io`", exit 101). Found by the first
# release build (2026-12-02), which passed the upstream index from the GitHub runner.
RUN set -eu; \
    printf '[net]\nretry = 5\n' > "${CARGO_HOME}/config.toml"; \
    case "${CARGO_REGISTRY_MIRROR}" in \
      *index.crates.io*) ;; \
      *) printf '\n[source.crates-io]\nreplace-with = "mirror"\n\n[source.mirror]\nregistry = "%s"\n' \
             "${CARGO_REGISTRY_MIRROR}" >> "${CARGO_HOME}/config.toml" ;; \
    esac

WORKDIR /app

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY vendor ./vendor
COPY src ./src
COPY examples ./examples
COPY profiles ./profiles

# `--locked` honours Cargo.lock verbatim. codegen-units = 1 for the cfsolve crate
# (Cargo.toml [profile.release.package.cfsolve]) makes the final link the long pole.
#
# The cache mount keeps /app/target across builds (BuildKit cache, not an image layer). Measured
# 2026-11-30, 12 cores, docs/deploy.md "Build baseline": cold build is unchanged (~320 s), but a
# build that only touched src/ drops from 271 s (everything recompiled) to ~13-19 s. `sharing=locked`
# serialises concurrent builds that share the cache; cargo's own lock would otherwise fail them.
RUN --mount=type=cache,target=/app/target,sharing=locked \
    cargo build --release --locked --features server --bin "${BIN}"

# Ship the stripped ELF only; file:line backtraces are not worth 5 MB in the image. Build locally
# when you need them. The binary is copied out of the cache mount in the same RUN that reads it.
RUN --mount=type=cache,target=/app/target,sharing=locked \
    cp "target/release/${BIN}" /cfsolve-server \
 && strip /cfsolve-server \
 && mkdir -p /out/profiles \
 && cp -R profiles/. /out/profiles/

# ---------------------------------------------------------------------------
# Runtime stage: Debian 12 slim (glibc), same release as the builder.
#
#   * BoringSSL is linked statically (cargo:rustc-link-lib=static=crypto / ssl,
#     build/main.rs:731-732): nothing from BoringSSL is installed here.
#   * `ldd target/release/challenge` lists exactly: libstdc++.so.6, libgcc_s.so.1, libm.so.6,
#     libc.so.6. libstdc++ comes from btls-sys linking `stdc++` (build/main.rs:616). Debian's
#     libstdc++6 package provides libstdc++.so.6 and libgcc_s.so.1; libm and libc are in the base.
#   * ca-certificates: cfsolve's TLS roots come from BoringSSL's own store; the system bundle is
#     kept so apt/https tooling and any debug shell behave normally. ~200 KB.
#   * Non-root with a fixed uid (10001) so Kubernetes runAsNonRoot / readOnlyRootFilesystem work.
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

ARG BIN
ENV RUST_BACKTRACE=1 \
    RUST_LOG=warn

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates \
      libstdc++6 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 10001 --no-create-home --shell /usr/sbin/nologin cfsolve \
 && mkdir -p /app /data \
 && chown cfsolve:cfsolve /data

WORKDIR /app
COPY --from=builder --chown=root:root /cfsolve-server /usr/local/bin/cfsolve-server
COPY --from=builder --chown=root:root /out/profiles /app/profiles

# Profiles are baked in and read-only. /data is the only writable path: DEBUG_ARTIFACTS_DIR
# (ticket 07b) points here when artifact capture is on. The default sink is None, so a normal
# deployment never writes to it.
USER 10001

EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/cfsolve-server"]
# No default CLI flags: every knob is an env var (docs/deploy.md). The exact flag surface is
# ticket 08's; until then `docker run image --help` is the only thing that works.
CMD []
