FROM rust:1.85-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p unisync-relay

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* && mkdir -p /data
COPY --from=builder /src/target/release/unisync-relay /usr/local/bin/unisync-relay
EXPOSE 8787
ENV UNISYNC_RELAY_BIND=0.0.0.0:8787
ENV UNISYNC_RELAY_DATA_DIR=/data
VOLUME ["/data"]
ENTRYPOINT ["/usr/local/bin/unisync-relay"]
