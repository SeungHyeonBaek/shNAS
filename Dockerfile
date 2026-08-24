FROM rust:1.88-alpine3.22@sha256:9dfaae478ecd298b6b5a039e1f2cc4fc040fc818a2de9aa78fa714dea036574d AS build
RUN apk add --no-cache musl-dev gcc openssl-dev openssl-libs-static pkgconf
WORKDIR /src
ARG SHNAS_CARGO_PROFILE=release
COPY rust/Cargo.toml rust/Cargo.lock* ./
RUN mkdir src \
 && printf 'fn main() {}\n' > src/main.rs \
 && cargo build --profile "$SHNAS_CARGO_PROFILE" \
 && rm -rf src
COPY rust/src ./src
RUN touch src/main.rs \
 && cargo build --profile "$SHNAS_CARGO_PROFILE" \
 && cp "/src/target/$SHNAS_CARGO_PROFILE/shnas" /src/shnas-bin

FROM alpine:3.22@sha256:14358309a308569c32bdc37e2e0e9694be33a9d99e68afb0f5ff33cc1f695dce
RUN addgroup -g 1000 nas && adduser -D -u 1000 -G nas nas \
 && apk add --no-cache ca-certificates curl ffmpeg libheif-tools docker-cli docker-cli-compose libgcc libcrypto3
WORKDIR /app
COPY --from=build /src/shnas-bin /usr/local/bin/shnas
COPY web /app/web
RUN find /app/web -type d -exec chmod 0755 {} + && find /app/web -type f -exec chmod 0644 {} +
COPY compose.yaml /app/compose.yaml
RUN mkdir /data /run/shnas-maintenance && chown nas:nas /data && chmod 0700 /run/shnas-maintenance
USER nas
ENV NAS_ROOT=/data NAS_STATIC=/app/web NAS_HOST=0.0.0.0 NAS_PORT=8080
EXPOSE 8080
VOLUME ["/data"]
CMD ["shnas","server"]
