# 两段构建：先把依赖编好，再编应用。运行镜像是 debian-slim + 非 root。
FROM rust:1-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
# 依赖层缓存：占位源码先编一次依赖，换真源码时只重编本 crate
RUN mkdir -p src \
    && printf 'fn main() {}\n' > src/main.rs \
    && printf '' > src/lib.rs \
    && cargo build --release --locked
COPY . .
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl sqlite3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 10001 app \
    && useradd -u 10001 -g app -M -s /usr/sbin/nologin app

COPY --from=build /app/target/release/timerbox-cloud /usr/local/bin/timerbox-cloud

USER 10001:10001
EXPOSE 3000
ENV TIMERBOX_BIND=0.0.0.0:3000 \
    TIMERBOX_DB=/data/timerbox.db \
    TIMERBOX_MASTER_KEY=/run/secrets/master.key \
    TZ=Asia/Shanghai

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD curl -fsS http://127.0.0.1:3000/healthz || exit 1

CMD ["timerbox-cloud"]