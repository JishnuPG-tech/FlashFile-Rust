FROM rust:slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml ./
COPY crates ./crates
COPY templates ./templates
RUN cargo build --release --bin flashfile

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /app/target/release/flashfile /usr/local/bin/flashfile
COPY webapp/dist /app/webapp/dist
COPY templates /app/templates
ENV PORT=8080
EXPOSE 8080
CMD ["flashfile"]
