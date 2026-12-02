FROM rust:1.88-slim AS builder
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev curl ca-certificates && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release -p writebook

FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 10001 -m slabs
COPY --from=builder /app/target/release/writebook /usr/local/bin/writebook
COPY --from=builder /app/writebook/assets /app/assets
RUN mkdir -p /data && chown -R slabs:slabs /app /data
USER slabs
ENV SLABS_BIND=0.0.0.0:3000
ENV DATABASE_URL=sqlite:///data/writebook.db?mode=rwc
ENV SLABS_STORAGE_DIR=/data/storage
ENV SLABS_ASSETS_DIR=/app/assets
ENV SLABS_LOG_FORMAT=json
EXPOSE 3000
HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -fsS http://127.0.0.1:3000/_slabs/health || exit 1
CMD ["writebook"]
