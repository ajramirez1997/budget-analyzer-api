FROM rust:1.88-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release --locked --bins

FROM debian:bookworm-slim AS runtime

WORKDIR /app
RUN apt-get update \
    && apt-get install --no-install-recommends -y ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home app

COPY --from=builder /app/target/release/rust-api-starter /usr/local/bin/rust-api-starter
COPY --from=builder /app/target/release/migrate /usr/local/bin/migrate
COPY --from=builder /app/migrations ./migrations

USER 10001:10001
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/rust-api-starter"]
