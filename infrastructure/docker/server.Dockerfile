# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY .cargo .cargo
COPY crates crates
RUN cargo build --release --locked -p game-server

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 game
COPY --from=build /src/target/release/game-server /usr/local/bin/game-server
USER game
ENV GAME_BIND=0.0.0.0:8080
EXPOSE 8080
CMD ["game-server"]
