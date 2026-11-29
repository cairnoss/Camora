FROM rust:bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY apps/web apps/web
COPY assets/branding assets/branding
RUN cargo build --release --locked -p camora

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --gid nogroup --home-dir /var/lib/camora camora \
    && install -d -o camora -g nogroup /var/lib/camora
COPY --from=build /src/target/release/camora /usr/local/bin/camora
ENV CAMORA_HOST=0.0.0.0 CAMORA_DATA_DIR=/var/lib/camora
EXPOSE 8765
VOLUME ["/var/lib/camora"]
USER camora
ENTRYPOINT ["/usr/local/bin/camora", "daemon", "run"]
