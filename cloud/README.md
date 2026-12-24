# TimerBox 云端

给 TimerBox 桌面端用的多租户云端服务：**认人**（租户、会话、邀请与开放注册）、**代跑**
（WorkBuddy、星驰 API、New API 站点签到、Zepp Life 刷步）、**存账**（任务镜像、运行记录、加密凭据、去重账本）、
**通知**（邮件、Webhook）与**看板**。电脑关机时，云端按计划替用户执行。

## 现在能做什么

- **账号**：邮箱密码登录（Argon2id）、邀请码注册、邮箱验证码开放注册、30 天会话（库里只存哈希）
- **设备**：网页生成 8 位配对码（10 分钟、一次性）→ 桌面端换设备令牌；可随时吊销，
  吊销后这台设备的任务镜像、排着没跑的云端作业和它专用的凭据一并清除。桌面端在下一次
  同步时（30 秒内）发现令牌失效，会把原来由云端执行的任务改回本机执行并提示用户
- **任务镜像**：桌面端配置变了就推快照，按设备隔离、按 `updated_at` 单调覆盖
- **网页触发**：本机任务的「立即执行」排一条命令，桌面端 30 秒内心跳取走并回执（同一任务 60 秒内不重复排）
- **云端执行**：桌面端对某个任务打开「由云端执行」后，
  - WorkBuddy 和星驰 API 后台签到支持多账号。每个任务单独保存加密授权，按北京时间调度。先查询，明确可领取后提交并回读。模拟上游已测试，真实账号尚未验收。
  - New API 站点签到：纯接口调用，不开浏览器。先查状态、已签则跳过；提交拿回执；
    提交后回执丢失只回查、绝不重发；限流按 `Retry-After` 退避（上限 3 小时）
  - Zepp Life 刷步：账号密码登录 → 查绑定设备 → 写步数 → 回读校验
  - 客户端切换执行位置需云端支持快照协议 2；云端刷步多账号需快照协议 3（`zepp_account_id`）。先升级云端，检查 /api/meta 的 snapshot_schema 为 3，再发布客户端。旧客户端按协议 2 推送时仍落到 `default` 凭据，普通快照继续兼容协议 1。
  - 每个任务按业务日和计划时点去重，错过多次只补最近一次；授权失效、结果不明、连续失败都会落到看板并触发通知
- **通知**：Webhook（通用 JSON / 企业微信 / 飞书 / 钉钉）与 SMTP 邮件。免打扰时段、
  同一任务同一天同一结论只发一条、失败按 10 分钟递增退避重试五次；可发测试消息
- **凭据**：只以密文进库（每租户一把派生密钥），界面只显示指纹；网页与桌面端都能一键撤销，撤销即删密文
- **运维**：套餐配额、站点级每日配额与整体暂停、封禁租户、全站审计、密钥轮换、
  `/metrics` 指标、安全响应头（CSP 等）、账号数据导出与注销

## 部署（Linux + Docker）

云端和客户端独立发版。按[云端版本管理](../docs/云端版本管理.md)准备版本镜像，首次部署用 `docker load -i timerbox-cloud.tar.gz` 导入。自行用 [Dockerfile](Dockerfile) 两段构建时，国内部署机加 `--build-arg APT_MIRROR=mirrors.tencentyun.com` 走内网 apt 源，否则 `apt-get update` 可能卡在 `deb.debian.org` 下载（CI 不传该参数，保持官方源）。下列初始化命令仅用于空目录，已有服务按下文升级，保留原主密钥和数据库。

前置：一个域名 A 记录指向服务器；80/443 可入；装了 Docker 与 Compose。服务器在大陆的话，
对外开放前域名要先完成 ICP 备案。

```sh
cd cloud
cp .env.example .env
$EDITOR .env                     # 域名、管理员邮箱、初始密码（≥12 位）

mkdir -p data secrets
openssl rand -out secrets/master.key 32
chmod 400 secrets/master.key
openssl rand -hex 24             # 复制到 .env 的 TIMERBOX_METRICS_TOKEN
sudo chown -R 10001:10001 data secrets/master.key   # 应用以 uid 10001 运行

docker compose up -d --no-build --pull never app
docker compose logs -f app       # 看到 "监听 0.0.0.0:3000" 与管理员创建日志
python3 -I ops/release.py verify # 服务就绪后复核运行版本
```

打开 `https://你的域名`，用 `.env` 里的管理员账号登录，然后：

1. 进「管理」→ 生成邀请码，把邀请链接发给要用的人（或在「运维」里切到开放注册）；
2. 进「设备」→「生成配对码」，在桌面端「设置 → 云端控制面」里填这 8 位；
3. 使用 WorkBuddy 或星驰 API 时，先部署包含这两种任务的新版服务，并为桌面端配置 HTTPS 地址。令牌过期后需切回本机更新授权。
4. 桌面端任务卡上打开「由云端执行」，该任务从此由云端按计划执行；
5. 需要通知的，在「通知」页配置 Webhook 或 SMTP，点「发送测试」确认能收到。

> 桌面端的默认云端地址是编译期常量：发布构建时设 `TIMERBOX_CLOUD_ORIGIN=https://你的域名`
> 再打包。自托管用户可以在设置页改掉，不需要重新编译。

> 管理员创建成功后，建议从 `.env` 同时移除 `TIMERBOX_ADMIN_EMAIL` 和 `TIMERBOX_ADMIN_PASSWORD`，再执行 `docker compose up -d --no-build --pull never`。
> 已有租户时启动不会改密码。

## 日常运维

```sh
docker compose ps
docker compose logs -f app
sh backup.sh                      # 宿主机在线备份并隔离还原校验
curl -s -H "Authorization: Bearer $TIMERBOX_METRICS_TOKEN" \
  https://你的域名/metrics | head   # Prometheus 文本格式
```

备份压缩保留 14 天，每次发布前检查数据库完整性并隔离还原。部署时请同步复制 `ops/` 目录。参见[备份与恢复演练](ops/备份恢复.md)、[后台监督和告警](ops/运行监测.md)及[长期稳定性验收](ops/稳定性测试.md)。

**升级与回滚**

管理页的「云端服务」显示版本、构建时间、提交、运行时长、协议、迁移及更新记录。桌面端设置也可以测试连接，查看版本和兼容状态。

旧服务若不支持 `--version-json`，首次接管需要安排维护窗口。先备份并验收，记录原容器的完整镜像 ID 并保留镜像及原 Compose 配置。导入新镜像并同步 Compose 和 ops 目录，在 `.env` 里设置实际的 `TIMERBOX_CLOUD_IMAGE=timerbox-cloud:0.2.0`。执行上面启动和复核命令。确认数据库迁移兼容后才能恢复旧镜像。此首次升级没有自动回滚点。

后续先导入目标镜像，再按[版本切换与回滚](ops/版本切换.md)操作。将示例版本替换为目标版本。

```sh
python3 -I ops/release.py switch timerbox-cloud:0.2.0
python3 -I ops/release.py list
python3 -I ops/release.py verify
```

**密钥轮换**：「管理 → 运维 → 立即轮换」把所有凭据与通知渠道的密文重新封装到下一版密钥，
逐行提交、不需要停机。建议每 3 到 6 个月一次，或怀疑泄露时立即执行。
注意这里换的是派生密钥的版本，不是 `secrets/master.key` 文件本身。

## 配置项

| 变量 | 默认 | 说明 |
|---|---|---|
| `TIMERBOX_DOMAIN` | — | compose 用，Caddy 据此申请证书 |
| `TIMERBOX_BIND` | `0.0.0.0:3000` | 应用监听地址 |
| `TIMERBOX_DB` | `/data/timerbox.db` | SQLite 路径 |
| `TIMERBOX_MASTER_KEY` | `/run/secrets/master.key` | 主密钥文件（32 字节 / 64 位十六进制 / base64） |
| `TIMERBOX_PUBLIC_URL` | `http://127.0.0.1:3000` | 拼邀请链接用 |
| `TIMERBOX_SECURE_COOKIES` | 由 `PUBLIC_URL` 推断 | 反代后必须是 `1` |
| `TIMERBOX_ADMIN_EMAIL` / `TIMERBOX_ADMIN_PASSWORD` | — | 首次启动创建管理员 |
| `TIMERBOX_REGISTRATION` | `invite` | `invite` / `open` / `closed`；页面上的设置优先 |
| `TIMERBOX_SMTP_URL` / `TIMERBOX_SMTP_FROM` | — | 系统发信邮箱，开放注册必需；必须同时给 |
| `TIMERBOX_METRICS_TOKEN` | — | `/metrics` 的 Bearer 口令。**不配就不提供该端点（404）**；配了但请求未带/带错令牌返回 **401**（带 `WWW-Authenticate: Bearer`）；指标含租户数、设备数与失败率，不要裸奔 |
| `TIMERBOX_AI_UPSTREAM_KEY` | — | 云端自带模型服务的上游密钥（桌面端「AI 管家」用）。**不配就不提供转发接口**，`/api/meta` 里也没有 `ai`。密钥只在环境变量里，不进库、不进日志 |
| `TIMERBOX_AI_UPSTREAM_BASE` | Agnes AI 地址 | 上游的 OpenAI 兼容基址。生产必须是 https，本机地址可以用 http |
| `TIMERBOX_AI_MODEL` | `agnes-3.0-flash` | 转发时用的模型名。客户端请求里的模型名一律被换成它 |
| `TIMERBOX_AI_DAILY_LIMIT` | `300` | 兜底的每账号每日转发上限，`0` 不限。会员档位有 AI 次数时以档位为准（Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800，历史档 300 / 500；会员开关关闭时 Free 记 0 回落此值）。内存计数，重启清零 |
| `TIMERBOX_ALIPAY_APP_ID` / `TIMERBOX_ALIPAY_APP_PRIVATE_KEY` / `TIMERBOX_ALIPAY_PUBLIC_KEY` | — | 支付宝开放平台应用与 RSA2 密钥（值可以是 PEM 文件路径或内容）。配了 APP_ID 后后两项必填；三项齐备后 `billing` 后台循环才会调 `alipay.data.bill.accountlog.query` 查账，不配则只做过期关闭、待支付订单不会自动确认到账 |
| `TIMERBOX_ALIPAY_GATEWAY` | `https://openapi.alipay.com/gateway.do` | 支付宝开放平台网关，仅测试/沙箱时才需要改 |
| `TIMERBOX_ALIPAY_QR_IMAGE` | — | 支付宝个人收款码图片：本地 png / jpg / webp 路径（≤512 KB），或直接给 `data:image/...;base64,...`。读入后经 `/api/app/membership` 的 `alipay_qr` 下发给桌面端支付弹窗；不配时弹窗提示联系管理员 |
| `TIMERBOX_ALLOW_EPHEMERAL_KEY` | `0` | 仅开发：密钥文件缺失时用进程内随机密钥 |
| `TIMERBOX_ALLOW_PRIVATE_SITES` | `0` | 仅开发：放行回环与内网地址，让 mock 上游能跑 |

## 套餐与配额

会员体系（`docs/云端付费会员制方案.md`）上线后共五档 + 历史档，有效档位取 `tenants.plan` 与有效订阅中较高者：

| 套餐 | 任务 | 凭据 | 每日云端作业 | 每日云端 AI | 说明 |
|---|---|---|---|---|---|
| free | 1（开关关闭时沿用旧值 10） | 3（旧值 5） | 30 | 30（开关关闭时记 0，回落全局值） | 默认档；`settings.membership_enabled` 控制新额度是否生效 |
| starter | 5 | 8 | 80 | 80 | 轻享版；新用户注册赠 1 个月 |
| plus | 15 | 20 | 200 | 200 | 个人版；老用户首发赠 1 个月 |
| pro | 40 | 50 | 400 | 400 | 畅享版 |
| max | 100 | 100 | 800 | 800 | 专业版 |
| legacy_pro / legacy_invite | 50 / 100 | 20 / 50 | 300 / 500 | 300 / 500 | 迁移产生，旧 `plan` 映射，不再新增 |

价格表与周期折扣由 `billing.rs` 与 `membership_plans` 表维护（月付原价、季付 95 折、半年 9 折、年付 8 折；首购特价仅首单月付）；旧 `invite` 档已由迁移 `0020` 转为 `legacy_invite`。

站点级还有一道全局闸：同一站点一天最多被云端访问 `site_limits.daily_cap` 次（默认 200），
管理员可以按站点调上限或整体暂停。这是为了避免一个站点被服务器 IP 打得太狠，连累所有租户。

## 安全模型（读一遍再用）

- **主密钥不在数据库里**：`secrets/master.key` 丢了，已存的凭据就解不开（用户需要重新开启云端执行）。
- **每个租户一把派生密钥**：`HKDF(master, "tenant:<id>")`；A 的密文 B 解不开，有单测。
- **凭据指纹是每租户密钥的 HMAC**：界面上只给人眼核对。用 HMAC 而不是对明文做哈希，
  库被拿走也猜不出明文（弱密码尤其），不同租户之间同一个密码的指纹也对不上。
- **密文绑定用途**：aad 里带「用途 + 主体」，密文被挪到别的任务或别的用途上就解不开。
- **会话与设备令牌只存哈希**：数据库被读走也换不到可用凭据。
- **出站地址不可信**：租户提供的站点地址与 Webhook 地址会先解析，只连公网地址，并把解析结果
  钉进客户端（防 DNS 重绑定）；内网、回环、链路本地一律拒绝。
- **先登记再提交**：签到前在账本登记，提交后结果不明只回查不重发。这是「结果待核实」的来源。
- **封禁即时生效**：被封的租户登录不了、会话清空、设备令牌也不认，云端也不再替它执行
  （已排下的作业留着，解封后接着跑）。
- **管理员看不到明文**：管理端只有租户、站点、动作与脱敏详情，没有任何读凭据明文的接口。
  宿主 root 理论上能拿主密钥，这是自托管无法消除的信任边界，条款里如实写了。
- **注销即硬删除**：租户行删除，任务、设备、凭据密文、运行记录随外键级联清除。

## 已知边界

- **要过人机验证的站点签不了**：New API 若给签到接口开了 Turnstile，浏览器里能过，
  纯接口调用过不去。这类任务会失败并显示站点的原话，只能留在本机执行。
- **AgentRouter** 当前桌面端暂停新增云端执行，已有托管任务可切回本机。浏览器重登模板仅在本机执行。参见[领取与交接说明](../docs/云端自动领取方案.md)。
- **云端刷步支持多账号**：每条刷步任务绑定一个启用的 Zepp 账号，同一账号只允许有一条云端刷步任务；旧客户端或未绑定账号的旧任务仍使用 `default` 凭据，只支持单账号。
- **本仓库只做过 mock 上游的自动化测试**，真实站点与 Zepp 接口没有在云端实测过；
  第一次上线请先用一个自己的账号观察几天。

## 目录

```
src/main.rs        启动：配置、密钥、迁移、监听、拉起执行器
src/web.rs         基础路由与页面（登录/看板/设备/管理/指标/安全头）
src/web_exec.rs    设备凭据 API、看板撤销凭据
src/web_notify.rs  通知设置页
src/web_account.rs 账号页：导出、审计、注销
src/web_admin.rs   运维页：注册方式、站点配额、密钥轮换、封禁
src/web_register.rs 开放注册、邮箱验证码、条款与隐私
src/executor/      作业队列、调度、运行记录、站点配额
src/newapi.rs      New API 签到（状态查询、提交、回执、回查）
src/后台签到.rs    WorkBuddy 和星驰 API 双端共用的签到流程
src/zepp.rs        Zepp Life 刷步
src/ledger.rs      业务日账本：登记、落定、结果不明
src/credentials.rs 凭据密文的存取、校验、撤销
src/notify.rs      Webhook / SMTP、免打扰、去重、重试
src/events.rs      运行结论 → 通知
src/quota.rs       套餐配额
src/rotation.rs    密钥轮换
src/settings.rs    全站设置（注册方式、密钥版本）
src/auth.rs        密码、会话、邀请码、CSRF、登录限速
src/repo.rs        TenantRepo：所有业务查询强制带 tenant_id
src/crypto.rs      主密钥 → 租户密钥 → 密封/解封（带版本）
src/http.rs        出站 HTTP：内网拦截、DNS 固定
migrations/        表结构
tests/isolation.rs       跨租户隔离测试
tests/device_api.rs      设备链路测试（配对/快照/触发/吊销）
tests/cloud_exec.rs      执行链路测试（签到/刷步/账本/通知/轮换/注册）
```
