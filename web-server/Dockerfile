# Tarn Server image. Built by .github/workflows/server.yml from a prebuilt
# tarn-server binary (bin/tarn-server-<arch>), see SERVER.md.
FROM ubuntu:24.04

ARG TARGETARCH
ENV DEBIAN_FRONTEND=noninteractive \
    HOME=/data \
    XDG_DATA_HOME=/data \
    XDG_CONFIG_HOME=/data/config \
    XDG_CACHE_HOME=/data/cache \
    TARN_PORT=8484

# tarn-server shares the desktop app's backend crate, so it links the same
# system libraries (no window is ever opened).
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates libwebkit2gtk-4.1-0 libgtk-3-0t64 libayatana-appindicator3-1 \
      librsvg2-2 libasound2t64 libssl3t64 libdbus-1-3 tzdata \
 && rm -rf /var/lib/apt/lists/*

COPY bin/tarn-server-${TARGETARCH} /usr/local/bin/tarn-server
RUN chmod +x /usr/local/bin/tarn-server && mkdir -p /data

VOLUME /data
EXPOSE 8484
CMD ["tarn-server"]
