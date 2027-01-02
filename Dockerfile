# syntax=docker/dockerfile:1.9
FROM rust:1.100.1-alpine3.25@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS build
WORKDIR /src
# Link crypto and the 7z header decoder statically on musl.
RUN apk add --no-cache openssl-dev openssl-libs-static xz-dev xz-static
# Leaves processors for playback while an update builds on the same server.
ARG CARGO_BUILD_JOBS=4
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY assets ./assets
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/mm /mm

FROM alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
# ffprobe measures the files; ffmpeg (drawtext, libx264) makes the message videos.
RUN apk add --no-cache ffmpeg age rclone libcrypto3 && adduser -D -H -u 1000 mm && install -d -o mm -g mm -m 700 /data
COPY --from=build /mm /usr/local/bin/mm
COPY LICENSE THIRD_PARTY_NOTICES.md third_party /usr/share/licenses/media-manager/
USER 1000:1000
EXPOSE 7000
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 CMD ["mm", "healthcheck"]
ENTRYPOINT ["mm"]
