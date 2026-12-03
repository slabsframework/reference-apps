# syntax=docker/dockerfile:1
# Build from the repository root:
#   docker build -f writebook/Dockerfile -t writebook .

FROM lukemathwalker/cargo-chef:latest-rust-1-slim AS chef
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
ARG TARGETARCH
ARG LITESTREAM_VERSION=v0.3.13
RUN apt-get update && apt-get install -y --no-install-recommends \
      pkg-config libssl-dev curl ca-certificates tar gzip \
    && rm -rf /var/lib/apt/lists/* \
    && ARCH="${TARGETARCH:-amd64}" \
    && curl -fsSL "https://github.com/benbjohnson/litestream/releases/download/${LITESTREAM_VERSION}/litestream-${LITESTREAM_VERSION}-linux-${ARCH}.tar.gz" \
      | tar -xz -C /usr/local/bin litestream \
    && chmod +x /usr/local/bin/litestream
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json -p writebook
COPY . .
RUN cargo build --release --locked -p writebook \
    && strip /app/target/release/writebook

FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r -g 10001 slabs \
    && useradd -r -u 10001 -g slabs -m slabs
COPY --from=builder /app/target/release/writebook /usr/local/bin/writebook
COPY --from=builder /usr/local/bin/litestream /usr/local/bin/litestream
COPY --from=builder /app/writebook/litestream.yml /etc/litestream.yml
COPY --from=builder /app/writebook/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY --from=builder --chown=root:root /app/writebook/assets /app/assets
RUN chmod +x /usr/local/bin/docker-entrypoint.sh \
    && chmod -R a-w /app/assets \
    && mkdir -p /data /data/storage \
    && chown -R slabs:slabs /data

# Entrypoint fixes root-owned mounted volumes (Fly.io, Railway, Docker) on boot
# and immediately drops privileges to `slabs` (10001:10001) via `setpriv`.
ARG SLABS_GIT_SHA=""
ENV HOME=/home/slabs
ENV SLABS_ENV=production
ENV SLABS_COOKIE_SECURE=true
ENV SLABS_TRUST_PROXY=true
ENV PORT=3000
ENV DATABASE_URL=sqlite:///data/writebook.db?mode=rwc
ENV SLABS_STORAGE_DIR=/data/storage
ENV SLABS_ASSETS_DIR=/app/assets
ENV SLABS_LOG_FORMAT=json
ENV SLABS_GIT_SHA=${SLABS_GIT_SHA}
EXPOSE 3000
HEALTHCHECK --interval=15s --timeout=3s --start-period=10s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${PORT:-3000}/health/ready" || exit 1
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
