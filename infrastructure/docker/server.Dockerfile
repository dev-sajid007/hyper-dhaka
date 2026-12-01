# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY .cargo .cargo
COPY crates crates
# SQL migrations are embedded into the binary at compile time.
COPY migrations migrations
RUN cargo build --release --locked -p game-server

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 game
COPY --from=build /src/target/release/game-server /usr/local/bin/game-server
# Generated map chunks only (the importer and its source extract stay in the repo).
COPY assets/maps/mirpur10/build /app/assets/maps/mirpur10/build
COPY assets/maps/mirpur10/LICENSE.md /app/assets/maps/mirpur10/LICENSE.md
WORKDIR /app
USER game
ENV GAME_BIND=0.0.0.0:8080 \
    GAME_ASSETS_DIR=/app/assets \
    GAME_WORLD=mirpur10
EXPOSE 8080
CMD ["game-server"]
