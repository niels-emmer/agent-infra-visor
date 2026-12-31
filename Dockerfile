# syntax=docker/dockerfile:1

# ---- build stage ------------------------------------------------------------
FROM rust:1.100-slim-bookworm AS build
WORKDIR /app
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

# ---- runtime stage ----------------------------------------------------------
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 app \
 && useradd --system --uid 10001 --gid app --home-dir /home/app --create-home --shell /usr/sbin/nologin app \
 && mkdir -p /data && chown -R app:app /data
COPY --from=build /app/target/release/visor /usr/local/bin/visor
ENV BIND_HOST=0.0.0.0 \
    PORT=8796 \
    DB_PATH=/data/visor.db \
    PUBLIC_BASE_URL=http://192.0.2.10:8796
USER 10001:10001
EXPOSE 8796
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD ["visor", "healthcheck"]
ENTRYPOINT ["visor"]
CMD ["serve"]
