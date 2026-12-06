# syntax=docker/dockerfile:1
# Axum / Actix / any binary crate. BIN is the binary name from Cargo.toml.
# Cargo registry and target/ are cached on the server, so rebuilds are incremental.
FROM rust:1-bookworm AS build
WORKDIR /app
COPY . .
ARG BIN=__BIN__
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release --bin "$BIN" \
    && cp "target/release/$BIN" /server

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 app
COPY --from=build /server /usr/local/bin/server
USER app
EXPOSE __PORT__
CMD ["server"]
