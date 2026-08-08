FROM rust:1.88-alpine3.22 AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY rust/Cargo.toml rust/Cargo.lock* ./
RUN mkdir src \
 && printf 'fn main() {}\n' > src/main.rs \
 && cargo build --release \
 && rm -rf src
COPY rust/src ./src
RUN touch src/main.rs && cargo build --release

FROM alpine:3.22
RUN addgroup -g 1000 nas && adduser -D -u 1000 -G nas nas \
 && apk add --no-cache ca-certificates curl ffmpeg docker-cli docker-cli-compose libgcc
WORKDIR /app
COPY --from=build /src/target/release/shnas /usr/local/bin/shnas
COPY web /app/web
RUN find /app/web -type d -exec chmod 0755 {} + && find /app/web -type f -exec chmod 0644 {} +
COPY compose.yaml /app/compose.yaml
RUN mkdir /data /run/shnas-maintenance && chown nas:nas /data && chmod 0700 /run/shnas-maintenance
USER nas
ENV NAS_ROOT=/data NAS_STATIC=/app/web NAS_HOST=0.0.0.0 NAS_PORT=8080
EXPOSE 8080
VOLUME ["/data"]
CMD ["shnas","server"]
