FROM rust:1.99.1-alpine3.24@sha256:44819b27be4c97b0e4d7203bd2e02c4820f97700211b6a37fb4c246a2de59383 AS build
RUN apk add --no-cache musl-dev gcc openssl-dev openssl-libs-static pkgconf python3 py3-brotli
WORKDIR /src
# Production defaults to the tunable optimized profile; builders can
# still pass --build-arg SHNAS_CARGO_PROFILE=release for an immediate rollback/A-B baseline.
ARG SHNAS_CARGO_PROFILE=release-optimized
COPY rust/Cargo.toml rust/Cargo.lock* ./
COPY rust/.cargo/config.toml ./.cargo/config.toml
RUN mkdir src \
 && printf 'fn main() {}\n' > src/main.rs \
 && cargo build --locked --profile "$SHNAS_CARGO_PROFILE" \
 && rm -rf src
COPY rust/src ./src
RUN touch src/main.rs \
 && cargo build --locked --profile "$SHNAS_CARGO_PROFILE" \
 && cp "/src/target/$SHNAS_CARGO_PROFILE/shnas" /src/shnas-bin

COPY scripts/precompress_assets.py /src/precompress_assets.py
COPY web /public
RUN python3 /src/precompress_assets.py /public --brotli require --manifest /src/public-assets.json \
 && find /public -type d -exec chmod 0755 {} + && find /public -type f -exec chmod 0644 {} +

FROM alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
# The pinned 3.24.4 base still ships openssl 3.5.9-r0, busybox 1.37.0-r31 and
# zlib 1.3.2-r1, whose fixes (openssl 3.5.10-r0, busybox 1.37.0-r32, zlib 1.4-r0)
# landed after the image was cut. Upgrade only the affected packages so the
# pinned digest stays the provenance anchor while the release still clears the
# HIGH/CRITICAL CVE gate.
# rclone is not optional tooling: backup.rs resolves off-device targets through it and
# fails the whole schedule with backup-rclone-unavailable when the binary is missing.
# It shipped in Dockerfile.maintenance-rclone before and was dropped from this image,
# which silently broke every rclone:// backup schedule. The package installs to
# /usr/bin/rclone, matching the NAS_RCLONE_BIN default, so no configuration is implied.
# openssh-server is started only in the container `sftp`, never in the others.
# bsdtar (libarchive-tools) reads the archives that are not ZIP files, in the sandbox of the converters.
RUN addgroup -g 1000 nas && adduser -D -u 1000 -G nas nas \
 && apk add --no-cache ca-certificates curl ffmpeg libheif-tools libgcc libcrypto3 rclone openssh-client-common openssh-server rsync tzdata libarchive-tools \
 && apk upgrade --no-cache libcrypto3 libssl3 busybox busybox-binsh ssl_client zlib \
 && apk list --installed libcrypto3 libssl3 busybox zlib
WORKDIR /app
COPY --from=build /src/shnas-bin /usr/local/bin/shnas
COPY --from=build /public /app/web
COPY --from=build /src/public-assets.json /app/public-assets.json
COPY compose.yaml /app/compose.yaml
RUN mkdir /data /run/shnas-maintenance /run/shnas-smb /run/shnas-nfs /run/shnas-sftp /run/shnas-sftp-status /run/shnas-dlna /var/lib/shnas-sftp \
 && chown nas:nas /data /run/shnas-smb /run/shnas-nfs /run/shnas-sftp /run/shnas-dlna \
 && chmod 0700 /run/shnas-maintenance /var/lib/shnas-sftp && chmod 0770 /run/shnas-smb /run/shnas-nfs /run/shnas-sftp /run/shnas-dlna
USER nas
ENV NAS_ROOT=/data NAS_STATIC=/app/web NAS_HOST=0.0.0.0 NAS_PORT=8080
# mimalloc keeps freed pages for reuse by default. Returning them right away keeps a
# loaded server near 85 MiB instead of ~240 MiB with the same throughput.
ENV MIMALLOC_PURGE_DELAY=0 MIMALLOC_ARENA_EAGER_COMMIT=0
# Last, and not in the build stage: a new version that changes only the web page then
# reuses the compiled server instead of building it again.
ARG SHNAS_SOURCE_REVISION=uncommitted-candidate
ENV SHNAS_SOURCE_REVISION=$SHNAS_SOURCE_REVISION
EXPOSE 8080
VOLUME ["/data"]
CMD ["shnas","server"]
