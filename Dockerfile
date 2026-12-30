FROM node:22-alpine AS game
COPY engine /engine
COPY art /art
RUN node /engine/tools/join.mjs /site /art

FROM rust:1-bookworm AS server
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
# what the server is built on first, so that a new version of the server alone is quick
RUN mkdir src && echo 'fn main(){}' >src/main.rs && cargo build --release --locked && rm -r src
COPY src src
RUN touch src/main.rs && cargo build --release --locked

FROM debian:bookworm-slim
WORKDIR /app
COPY LICENSE NOTICE ./
COPY --from=server /build/target/release/saltpine-server ./
COPY --from=game /site site
RUN useradd --uid 1000 --user-group --no-create-home saltpine && mkdir -p /data /app/packs && chown saltpine /data
ENV DATA=/data
USER saltpine
VOLUME /data
EXPOSE 8742
HEALTHCHECK --interval=30s --timeout=5s CMD ["./saltpine-server","--health"]
CMD ["./saltpine-server"]
