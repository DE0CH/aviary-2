# syntax=docker/dockerfile:1.7

FROM node:22-bookworm-slim AS web-builder
WORKDIR /app/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS rust-builder
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
RUN cargo build --release --workspace --bins

FROM debian:bookworm-slim AS runtime-base
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 curl && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home aviary
USER aviary
WORKDIR /home/aviary

FROM runtime-base AS aviary-edge
COPY --from=rust-builder /app/target/release/aviary-edge /usr/local/bin/aviary-edge
COPY --from=web-builder /app/web/dist /srv/aviary-web
ENV AVIARY_STATIC_DIR=/srv/aviary-web
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/aviary-edge"]

FROM runtime-base AS aviary-server
COPY --from=rust-builder /app/target/release/aviary-server /usr/local/bin/aviary-server
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/aviary-server"]

FROM runtime-base AS aviary-orchestrator
COPY --from=rust-builder /app/target/release/aviary-orchestrator /usr/local/bin/aviary-orchestrator
EXPOSE 8082
ENTRYPOINT ["/usr/local/bin/aviary-orchestrator"]

FROM debian:bookworm-slim AS aviary-gateway
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 curl wireguard-tools iproute2 && rm -rf /var/lib/apt/lists/*
COPY --from=rust-builder /app/target/release/aviary-gateway /usr/local/bin/aviary-gateway
COPY scripts/gateway-entrypoint.sh /usr/local/bin/gateway-entrypoint.sh
RUN chmod +x /usr/local/bin/gateway-entrypoint.sh
EXPOSE 8083 8084 51820/udp
ENTRYPOINT ["/usr/local/bin/gateway-entrypoint.sh"]

FROM runtime-base AS aviary-supervisor
COPY --from=rust-builder /app/target/release/aviary-supervisor /usr/local/bin/aviary-supervisor
ENTRYPOINT ["/usr/local/bin/aviary-supervisor"]
