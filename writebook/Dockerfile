# syntax=docker/dockerfile:1
# Build directly from this app directory:
#   docker build -t writebook .

# Pinned to the cargo-chef and Rust versions that `slabs new app` uses, so the
# toolchain changes only when this line does. Each Slabs release moves it to
# the generator's new tag.
FROM lukemathwalker/cargo-chef:0.1.78-rust-1.100.1-slim-bookworm AS chef
WORKDIR /app

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
ARG TARGETARCH
# Each download is checked against its SHA-256 before it runs. Change a
# version and its hashes together.
ARG LITESTREAM_VERSION=v0.3.13
ARG LITESTREAM_SHA256_AMD64=eb75a3de5cab03875cdae9f5f539e6aedadd66607003d9b1e7a9077948818ba0
ARG LITESTREAM_SHA256_ARM64=9585f5a508516bd66af2b2376bab4de256a5ef8e2b73ec760559e679628f2d59
ARG TAILWIND_VERSION=v4.1.4
ARG TAILWIND_SHA256_X64=0fa8bbb8beca7242f6455bf01bbe35d3083878f6308ec4a4cec30aed16bca46d
ARG TAILWIND_SHA256_ARM64=a14537ef51a99c1a55c3764b73b81681d84ff75197ad766f9a6628d610cf274f
RUN apt-get update && apt-get install -y --no-install-recommends \
      pkg-config libssl-dev curl ca-certificates tar gzip \
    && rm -rf /var/lib/apt/lists/* \
    && ARCH="${TARGETARCH:-amd64}" \
    && case "${ARCH}" in \
         amd64) LS_SHA256="${LITESTREAM_SHA256_AMD64}" ;; \
         arm64) LS_SHA256="${LITESTREAM_SHA256_ARM64}" ;; \
         *) echo "No pinned Litestream download for ${ARCH}" >&2; exit 1 ;; \
       esac \
    && curl -fsSL -o /tmp/litestream.tar.gz \
      "https://github.com/benbjohnson/litestream/releases/download/${LITESTREAM_VERSION}/litestream-${LITESTREAM_VERSION}-linux-${ARCH}.tar.gz" \
    && echo "${LS_SHA256}  /tmp/litestream.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/litestream.tar.gz -C /usr/local/bin litestream \
    && rm /tmp/litestream.tar.gz \
    && chmod +x /usr/local/bin/litestream \
    && case "${ARCH}" in \
         amd64) TW_ARCH="x64" TW_SHA256="${TAILWIND_SHA256_X64}" ;; \
         arm64) TW_ARCH="arm64" TW_SHA256="${TAILWIND_SHA256_ARM64}" ;; \
       esac \
    && curl -fsSL -o /usr/local/bin/tailwindcss \
      "https://github.com/tailwindlabs/tailwindcss/releases/download/${TAILWIND_VERSION}/tailwindcss-linux-${TW_ARCH}" \
    && echo "${TW_SHA256}  /usr/local/bin/tailwindcss" | sha256sum -c - \
    && chmod +x /usr/local/bin/tailwindcss
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN mkdir -p /app/assets/styles \
    && /usr/local/bin/tailwindcss -i /app/assets/input.css -o /app/assets/styles/app.css --minify
RUN mkdir -p /app/public \
    && cargo build --release --locked \
    && strip /app/target/release/writebook

FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r -g 10001 slabs \
    && useradd -r -u 10001 -g slabs -m slabs
COPY --from=builder /app/target/release/writebook /usr/local/bin/writebook
COPY --from=builder /usr/local/bin/litestream /usr/local/bin/litestream
COPY --from=builder /app/litestream.yml /etc/litestream.yml
COPY --from=builder /app/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY --from=builder --chown=root:root /app/assets /app/assets
COPY --from=builder --chown=root:root /app/public /app/public
RUN chmod +x /usr/local/bin/docker-entrypoint.sh \
    && chmod -R a-w /app/assets /app/public \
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
ENV SLABS_PUBLIC_DIR=/app/public
ENV SLABS_LOG_FORMAT=json
ENV SLABS_GIT_SHA=${SLABS_GIT_SHA}
# Each Argon2id password check allocates a 19 MiB buffer. By default glibc retains freed
# buffers that size in per-thread arenas (up to 8 on a 1 vCPU VM), which can hold 150+ MiB
# RSS after sequential logins. Capping arenas and fixing the mmap threshold at 1 MiB returns
# large freed buffers to the OS immediately.
ENV MALLOC_ARENA_MAX=2
ENV MALLOC_MMAP_THRESHOLD_=1048576
EXPOSE 3000
HEALTHCHECK --interval=15s --timeout=3s --start-period=10s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${PORT:-3000}/health/ready" || exit 1
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
