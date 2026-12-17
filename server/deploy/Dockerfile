FROM rust:1-slim AS builder
WORKDIR /app
COPY Cargo.toml ./
COPY crates ./crates
COPY server ./server
RUN cargo build --release --bin agentchat-signaling

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/agentchat-signaling /usr/local/bin/agentchat-signaling
ENV AGENTCHAT_BIND=0.0.0.0:8080
EXPOSE 8080
CMD ["agentchat-signaling"]
