# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS builder
WORKDIR /src
# apps/desktop/src-tauri is excluded from the workspace, so it is not needed here.
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# Workspace members must all be present for cargo to load the manifest.
COPY contrib ./contrib
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build -p plume-server --release --locked \
    && cp target/release/plume-server /plume-server

FROM debian:bookworm-slim
# innoextract unpacks GOG / Inno Setup installers, p7zip-full (7z) handles NSIS.
# unrar (Debian non-free) unpacks .rar: Debian's p7zip-full lists RAR but ships without the
# RAR codec ("Unsupported Method" on every file), and most game releases are RAR.
# (unrar-free is left out: its CLI differs from `unrar x` and cannot read RAR5.)
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl innoextract p7zip-full unrar \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin plume \
    && mkdir -p /games /data \
    && chown plume /games /data
# Optional: Wine (with its 32-bit half, which Inno Setup installers need) and a virtual display,
# so `[unpack] run_installers` can install repacks (FitGirl, DODI, ...). About 2 GB more.
#   docker build --build-arg WINE=true -t plume-server .
ARG WINE=false
RUN if [ "$WINE" = "true" ]; then \
        dpkg --add-architecture i386 \
        && apt-get update \
        && apt-get install -y --no-install-recommends wine wine32:i386 wine64 xvfb xauth \
        && rm -rf /var/lib/apt/lists/*; \
    fi
COPY --from=builder /plume-server /usr/local/bin/plume-server
ENV PLUME_BIND=0.0.0.0:7878 \
    PLUME_LIBRARY=/games \
    PLUME_DATA_DIR=/data
USER plume
VOLUME ["/games", "/data"]
EXPOSE 7878
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:7878/api/v1/info >/dev/null || exit 1
ENTRYPOINT ["plume-server"]
