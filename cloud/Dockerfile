# 两段构建：先把依赖编好，再编应用。运行镜像是 debian-slim + 非 root。
#
# 版本钉死，不用 `rust:1-bookworm`：那是「当天最新的 1.x」。本地与 CI 都钉在
# rust-toolchain.toml 的 1.96.0，服务器却现拉一个新版编译 —— clippy 与 edition
# 的行为差别会让「CI 绿、docker build 挂」或者反过来，且只在部署那一刻暴露。
# 改版本时与 rust-toolchain.toml 一起改，`scripts/toolchain-pin.mjs` 会拦住漏改。
FROM rust:1.96.0-bookworm AS build
WORKDIR /app
# 部署机到 crates.io 不可达（2026-12-14 实测卡在 `Updating crates.io index`），
# 只有 rsproxy 镜像通。写进 $CARGO_HOME 而不是仓库里的 .cargo/config.toml —— 
# 后者会让本地 `cd cloud && cargo test` 也被换成镜像源。
ARG USE_RSPROXY=1
RUN if [ "$USE_RSPROXY" = 1 ]; then \
    printf '[source.crates-io]\nreplace-with = "rsproxy-sparse"\n\n[source.rsproxy-sparse]\nregistry = "sparse+https://rsproxy.cn/index/"\n' > "$CARGO_HOME/config.toml"; fi
# 1.9G 内存 + 2G swap 的部署机：293 个包按默认并行编会 OOM，钉到 2 路。
ENV CARGO_BUILD_JOBS=2
COPY Cargo.toml Cargo.lock ./
# 依赖层缓存：占位源码先编一次依赖，换真源码时只重编本 crate
RUN mkdir -p src \
    && printf 'fn main() {}\n' > src/main.rs \
    && printf '' > src/lib.rs \
    && cargo build --release --locked
COPY . .
ARG TIMERBOX_REVISION
ARG TIMERBOX_BUILT_AT
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM debian:bookworm-slim
ARG TIMERBOX_VERSION
ARG TIMERBOX_REVISION
ARG TIMERBOX_BUILT_AT
# 部署机（国内）到 deb.debian.org 下载 8.8MB 的 Packages 会挂住十分钟以上（2026-12-15 实测，
# BuildKit 构建容器内必现；apt 默认无超时）。CI 不传该参数保持官方源；部署机构建时传
# --build-arg APT_MIRROR=mirrors.tencentyun.com 改用内网源。Acquire 超时与重试兜底，
# 即使源短暂卡住也能快速失败重试，不会无限挂起。
ARG APT_MIRROR=
LABEL org.opencontainers.image.version="$TIMERBOX_VERSION" \
      org.opencontainers.image.revision="$TIMERBOX_REVISION" \
      org.opencontainers.image.created="$TIMERBOX_BUILT_AT"
RUN if [ -n "$APT_MIRROR" ]; then \
        sed -i "s|http://deb.debian.org|http://$APT_MIRROR|g" /etc/apt/sources.list.d/debian.sources; \
    fi \
    && apt-get -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=3 update \
    && apt-get install -y --no-install-recommends ca-certificates curl sqlite3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 10001 app \
    && useradd -u 10001 -g app -M -s /usr/sbin/nologin app

COPY --from=build /app/target/release/timerbox-cloud /usr/local/bin/timerbox-cloud

USER 10001:10001
EXPOSE 3000
ENV TIMERBOX_BIND=0.0.0.0:3000 \
    TIMERBOX_DB=/data/timerbox.db \
    TIMERBOX_MASTER_KEY=/run/secrets/master_key \
    TZ=Asia/Shanghai

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD curl -fsS http://127.0.0.1:3000/healthz || exit 1

CMD ["timerbox-cloud"]
