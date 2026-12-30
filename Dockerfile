# Multi-stage Dockerfile for the FrenchAdmin Rust runtime (MSRV 1.94.0, edition 2024).
# Uses Debian Trixie (glibc 2.41, GCC 14 / GLIBCXX_3.4.33) because the prebuilt
# static `ort_sys 2.0.0-rc.15` archive requires GLIBC_2.39 and GLIBCXX_3.4.31.
# `ort` links ONNX Runtime statically — no external libonnxruntime.so is required.

FROM node:24-slim AS web-builder

WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1.94-trixie AS builder

WORKDIR /src

# Copy workspace manifests first, then crate sources.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

# Build the unified CLI/server binary in release mode (LTO thin).
RUN cargo build --release --locked -p frenchadmin-cli \
    && strip /src/target/release/frenchadmin

FROM debian:trixie-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libgcc-s1 \
        libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 frenchadmin \
    && useradd --system --uid 10001 --gid 10001 --home-dir /var/lib/frenchadmin --shell /usr/sbin/nologin frenchadmin \
    && mkdir -p /var/lib/frenchadmin/artifacts /models \
    && chown -R frenchadmin:frenchadmin /var/lib/frenchadmin /models

COPY --from=builder /src/target/release/frenchadmin /usr/local/bin/frenchadmin
COPY --from=web-builder /web/dist /app/web/dist
COPY scripts/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY THIRD-PARTY-NOTICES.md /usr/share/doc/frenchadmin/THIRD-PARTY-NOTICES.md

RUN chmod 0755 /usr/local/bin/frenchadmin /usr/local/bin/docker-entrypoint.sh

USER 10001:10001
WORKDIR /var/lib/frenchadmin

EXPOSE 8080
ENV PORT=8080 \
    FRENCHADMIN_ARTIFACT_DIR=/var/lib/frenchadmin/artifacts \
    FRENCHADMIN_SPACE_ID=bge-m3-onnx-int8-ort2 \
    FRENCHADMIN_WEB_DIST=/app/web/dist \
    RUST_LOG=info

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["serve"]
