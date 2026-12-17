# syntax=docker/dockerfile:1
# Build from the repository root:
#   docker build -f contrib/plume-questarr/Dockerfile -t plume-questarr .
FROM rust:1-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY contrib ./contrib
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build -p plume-questarr --release --locked \
    && cp target/release/plume-questarr /plume-questarr

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10002 --home-dir /data --shell /usr/sbin/nologin bridge \
    && mkdir -p /data && chown bridge /data
COPY --from=builder /plume-questarr /usr/local/bin/plume-questarr
ENV BRIDGE_BIND=0.0.0.0:7879 \
    BRIDGE_STATE=/data/plume-questarr-state.json
USER bridge
VOLUME ["/data"]
EXPOSE 7879
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7879/healthz >/dev/null || exit 1
ENTRYPOINT ["plume-questarr"]
