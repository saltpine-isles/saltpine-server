FROM node:22-alpine AS game
COPY engine /engine
COPY art /art
# put together, and every text file once more, made small for the way
RUN node /engine/tools/join.mjs /site /art && find /site -type f \( -name '*.mjs' -o -name '*.html' -o -name '*.json' -o -name '*.svg' \) -exec gzip -9 -k {} + && mkdir -p /empty/data /empty/app/packs

FROM rust:1-slim-bookworm AS server
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
# one file that needs nothing beside it
ENV RUSTFLAGS="-C target-feature=+crt-static"
# what the server is built on first, so that a new version of the server alone is quick
RUN mkdir src && echo 'fn main(){}' >src/main.rs && T=$(rustc -vV | sed -n 's/^host: //p') && cargo build --release --locked --target $T && rm -r src
COPY src src
RUN T=$(rustc -vV | sed -n 's/^host: //p') && touch src/main.rs && cargo build --release --locked --target $T && cp target/$T/release/saltpine-server /saltpine-server

# Nothing but the game: no shell, no tools, nothing for anybody to use who should not be here
FROM scratch
WORKDIR /app
COPY LICENSE NOTICE ./
COPY --from=server /saltpine-server ./
COPY --from=game /site site
COPY --from=game --chown=1000:1000 /empty/ /
ENV DATA=/data
USER 1000:1000
VOLUME /data
EXPOSE 8742
HEALTHCHECK --interval=30s --timeout=5s CMD ["/app/saltpine-server","--health"]
CMD ["/app/saltpine-server"]
