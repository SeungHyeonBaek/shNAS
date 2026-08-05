FROM python:3.12.11-alpine3.22
RUN addgroup -g 1000 nas && adduser -D -u 1000 -G nas nas
WORKDIR /app
COPY server.py nasctl.py /app/
COPY web /app/web
COPY webdav.py /app/webdav.py
RUN apk add --no-cache "ffmpeg=7.1.1-r0" docker-cli docker-cli-compose && pip install --no-cache-dir "cryptography==45.0.7"
RUN mkdir /data /run/mynas-maintenance && chown nas:nas /data && chmod 0700 /run/mynas-maintenance
USER nas
ENV NAS_ROOT=/data NAS_HOST=0.0.0.0 NAS_PORT=8080
EXPOSE 8080
VOLUME ["/data"]
CMD ["python3", "/app/server.py"]
