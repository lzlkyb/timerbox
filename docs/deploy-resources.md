# TimerBox 云端资源占用

> ⚠️ **本文档已迁移**：服务器架构与规范的权威版本在 `D:/AItool/服务器/`（README + architecture/ + standards/ + templates/）。
> 这里保留的是与 TimerBox 项目强相关的测量细节；通用规范以服务器文件夹为准。


> 服务器：2 核 / 1.9G 内存（available **1495M**）/ 2G swap / 41G 可用磁盘

## 一、结论先给

**应用本身一点都不重，重的是外面的壳。**

| 形态 | 内存（稳态） | 占服务器可用内存 |
|---|---|---|
| 裸二进制（systemd） | **约 9 MB** | 0.6% |
| + Caddy 反代（systemd 跑） | 约 30~45 MB | 2~3% |
| + 全套 Docker（compose） | 约 150~220 MB | 10~15% |

实测应用本体：**空闲 8.6 MB、跑完 60 轮请求后 10.0 MB**。这是 Rust + axum + SQLite，无 GC、无 VM。

换句话说：**Docker 那层固定开销（约 150 MB）是应用本身的 17 倍。** 如果觉得"太占资源"，要砍的不是架构，是容器层。

---

## 二、实测数据（不是估算）

### 本机实测（Windows release 二进制）

启动参数：SQLite 临时库、5 条连接池、创建管理员、监听本地端口。

| 时刻 | WorkingSet | Private | 线程 |
|---|---|---|---|
| 启动后 8 秒（空闲） | **8.6 MB** | 3.2 MB | 22 |
| 再等 20 秒 | 8.7 MB | 3.2 MB | 22 |
| 60 轮 × 2 请求后 | **10.0 MB** | 3.6 MB | 22 |

请求 120 次，内存只涨 1.4MB 且不回落（Rust 无 GC，正常行为，不是泄漏）。

Linux 上通常比 Windows 更低（Windows 的 WorkingSet 含一部分系统映射），所以服务器上的真实值大概率在 **8~12 MB**。

### 业界基线对照

同一口径（容器、`docker stat`、空闲）的公开基准：

| 服务 | 空闲 RSS | 来源 |
|---|---|---|
| Axum 0.8（Rust，连 Postgres 无请求） | **2.6 MB** | NpgsqlRest Benchmark 2026-11 |
| Actix-web 4.20 | 3.4 MB | 同上 |
| Go 1.27 net/http | 4.9 MB | 同上 |
| Rust Axum/Actix 通用区间 | 3~15 MB | CodeArchaeology 2026-02 |
| Express 5.3（Node，4 worker 合计） | 102.7 MB | NpgsqlRest |
| Fastify 5.12（4 worker） | 123.6 MB | 同上 |
| FastAPI 0.165（4 worker） | 188.9 MB | 同上 |
| Spring Boot 4.2（JVM） | 1,620 MB（峰值） | 同上 |

**TimerBox 的 8.6MB 落在 Axum 一档的合理位置**——比 hello-world 的 2.6MB 高，因为带了 SQLite 连接池 5 条、密钥环、基本认证、完整业务路由和模板渲染，不是空路由。这是正常成本，不是浪费。

作为反证：同一份基准里 Axum 在「大数据包」测试中峰值冲到 **133 MB**。所以「Rust 省内存」的前提是负载形态不恶劣，不是无条件成立。

### 反代的内存（多个来源交叉）

| 来源 | Caddy 空闲 | 口径 |
|---|---|---|
| homelabbing.io 2025 | 12 MB | 裸进程 |
| techplained 2026-09 | 8.3 MiB（nginx）/ Caddy 更高 | 各自容器内 |
| cloudzy | 15~25 MB | VPS |
| technewsdaily | 25~35 MB | 裸进程 |
| computingforgeeks 2026 | 53.1 MB | 压测环境 |

取值 **15~30 MB** 比较稳。对比 nginx 的 **2~8 MB**——Caddy 多花的 20MB 买的是自动 ACME 证书续期，省掉 certbot 定时任务和证书过期事故。对这个项目，这笔钱值得花。

### Docker 层（这才是大头）

| 组件 | 稳态 |
|---|---|
| dockerd | 80~120 MB |
| containerd | 25~35 MB |
| 每个容器的 shim | 约 10 MB × 2 个 |
| **合计** | **约 150~190 MB** |

这部分与应用无关，只要用 Docker 就要付。

---

## 三、几种部署形态的完整账

| | 裸二进制 | systemd + Caddy | Docker compose |
|---|---|---|---|
| 应用 | 9 MB | 9 MB | 9 MB + shim 10 MB |
| TLS 终止 | ✗（服务不带 TLS） | Caddy 15~30 MB | Caddy 容器 + shim |
| 容器运行时 | — | — | 150~190 MB |
| **合计** | 9 MB | **30~45 MB** | **约 150~220 MB** |
| 占 1495M 可用 | 0.6% | 2~3% | 10~15% |
| 自动证书 | 无 | ✓ | ✓ |
| 升级方式 | 换文件 + restart | 换文件 + restart | pull + up -d |
| 依赖 Docker Hub | 否 | 否 | **是**（该机器实测不通） |

**注意：服务本身不带 TLS 服务端。** `Cargo.toml` 里的 rustls 只给 `reqwest`（出站请求）和 `lettre`（SMTP）用，不提供入站 HTTPS。所以反代不是可选项——除非在 Rust 侧接 `axum-server` + `rustls` 自己终结 TLS，那样会丢掉 ACME 自动续期，不值得。

---

## 四、为什么不建议在服务器上编译

如果走「服务器本机 `cargo build --release`」：

| 资源 | 编译期占用 |
|---|---|
| 内存 | **需要 1.2~2G**，超过 1495M 可用 → 大量走 swap |
| swap 抖动 | 2 核 + swap 反复换入换出，同类规模 25~40 分钟 |
| 磁盘 | Rust 工具链 1.2G + `target/` **3~5G** |
| 风险 | OOM killer 可能在链接阶段杀掉 rustc，失败且不告诉你原因 |

`Cargo.lock` 里 293 个包，含 sqlx / rustls / ring / hyper / tokio / argon2。这是**编译**的重，不是**运行**的重——两者差两个数量级，不要混为一谈。

**编译放 CI，运行放服务器。**

---

## 五、能扛多少用户

真正的瓶颈不是内存（9MB 几乎可以忽略），是**执行器串行**和 **SQLite 单写者**。

`AppState` 全部内容：

```rust
pub struct AppState {
    pub pool: SqlitePool,          // max_connections(5)
    pub keys: Arc<Keyring>,        // 主密钥派生的密钥环
    pub config: Arc<Config>,
    pub login_failures: Arc<LoginFailures>,
    pub pair_failures: Arc<LoginFailures>,
}
```

没有缓存层、没有内存队列、不加载全表。执行器 30 秒一轮、每轮 `ORDER BY run_at LIMIT 8`，用完即弃。

| 规模 | 判断 |
|---|---|
| 1~10 租户 | 毫无压力，CPU 基本空闲 |
| 10~50 租户 | 舒适 |
| 50~200 租户 | 可行，但要接受同时段作业排队 |
| 200+ | 执行器并行化 + 换 Postgres |

### 具体容量推算

100 租户 × 每天 2 个任务，集中在 7:00~8:00：

- 200 作业 / 60 分钟 ≈ 3.3 个/分钟
- 处理能力 8 个 × 2 轮/分钟 = 16 个/分钟
- **5 倍余量**

若 200 个作业全卡在 7:00 整点：16 个/分钟 → 约 12 分钟跑完，部分用户会看到签到延迟。

**这是架构问题，不是内存问题。** 加内存解决不了排队，改并发模型才能。

---

## 六、磁盘

| 项 | 估算 |
|---|---|
| 空库 | 420 KB（19 张表 + 6 个迁移记录） |
| 每个租户 | 约 50~200 KB（任务镜像、运行记录、审计） |
| 100 租户一年 | 约 50~200 MB |
| 备份 | 每天 gzip，保留 14 天。200MB 库约 14 × 40MB ≈ 560MB |

`backup.sh` 是 14 天滚动。租户上千时改成每周全量 + 每日增量。

---

## 七、真要省，省哪里

按性价比排序：

1. **不用 Docker → 省 150~190 MB。** 这是唯一的数量级差异。这台机器 Docker Hub 还不通（实测 `registry-1.docker.io` 超时 10 秒），本来就得绕过。
2. **Caddy 换 nginx → 省 15~25 MB。** 换来的是手动 certbot。除非内存真的告急，否则不划算。
3. **SQLite 调 `cache_size`** → 默认 `-2000`（约 2MB/连接 × 5 = 上限 10MB），已经不浪费。`mmap_size` 默认 0，可以不动。
4. **容器加 `mem_limit`** → 不省，但防止异常情况失控，建议设 256M。

---

## 八、部署后怎么验

```sh
# systemd 形态
systemctl status timerbox-cloud
ps -o rss= -p $(systemctl show -p MainPID --value timerbox-cloud) | awk '{printf "%.1f MB\n", $1/1024}'

# Docker 形态
docker stats --no-stream

# 宿主整体
free -h
```

把这个数字记下来，作为基线。以后怀疑「内存涨了」时跟它比，不要跟本文的估算比。
