FROM rust:1-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps/desktop/src-tauri/Cargo.toml ./apps/desktop/src-tauri/Cargo.toml
RUN mkdir -p apps/desktop/src-tauri/src \
    && printf 'fn main() {}\n' > apps/desktop/src-tauri/src/main.rs \
    && printf '\n' > apps/desktop/src-tauri/src/lib.rs \
    && printf 'fn main() {}\n' > apps/desktop/src-tauri/build.rs \
    && cargo build --locked --release -p unisync-relay

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin unisync \
    && mkdir -p /data \
    && chown -R unisync:unisync /data
COPY --from=builder /src/target/release/unisync-relay /usr/local/bin/unisync-relay
USER unisync
EXPOSE 8787
ENV UNISYNC_RELAY_BIND=0.0.0.0:8787
ENV UNISYNC_RELAY_DATA_DIR=/data
VOLUME ["/data"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD bash -c 'exec 3<>/dev/tcp/127.0.0.1/8787 && printf "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n" >&3 && grep -q "\"ok\":true" <&3'
ENTRYPOINT ["/usr/local/bin/unisync-relay"]
