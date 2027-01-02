# syntax=docker/dockerfile:1

# The server for several users, with the web viewer and the command that looks after the catalog.
# Build it from the top of the repository:
#
#     docker build -f deploy/Dockerfile -t cirtoverria .

FROM node:24-bookworm-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web ./
RUN npm run build

FROM rust:1-bookworm AS programs
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
        -p cva-server --features cva-server/sign-in,cva-server/catalog \
        -p cva-admin \
    && mkdir /out \
    && cp target/release/cva-server target/release/cva-admin /out/
# Volumes take over who these belong to. Where the files of projects are, and unsaved changes.
RUN mkdir -p /data/projects /data/unsaved

# No shell and no package manager: only what the programs need, and certificates to check those of
# the login server with.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=programs /out/cva-server /out/cva-admin /usr/local/bin/
COPY --from=web /src/web/dist /web
COPY --from=programs --chown=nonroot:nonroot /data /data
VOLUME ["/data/projects", "/data/unsaved"]
EXPOSE 8017
ENTRYPOINT ["cva-server"]
