# TimerBox 云端更新记录

## 未发布
- 新增魔搭 ModelScope（`modelscope-checkin` / `modelscope-access`）后台签到：以用户提供的 `ms-` 令牌经 `Cookie: m_session_id=` 调用官方接口，状态只读魔粒账单（当日 EARN 记录才算到账），签到打 `login/info`（幂等触发），HTTP 403 按风控重试而非登录失效。新增共享协议模块 `modelscope.rs`、站点凭据校验、状态与回执解析、`/api/meta` 的 `modelscope` 能力位（旧桌面端按不支持处理）。无 API 版本与快照协议变化，旧客户端兼容。

- 会员体系第四刀（方案 §5–§10）：新增迁移 `0021_user_notices.sql`（只追加，站内通知 `user_notices` 表 + `(tenant_id, dedup)` 唯一索引）。新增 `notices.rs`（通知创建/列表/计数/单条已读/全部已读，`dedup` 非空时重复写入返回原记录，带单测）、`membership_notify.rs`（购买到账、兑换码到账、赠送、退款登记、到期前 7/3/1 天提醒与到期回落通知，均按 dedup 幂等）、`membership_gifts.rs`（老用户首发赠送 `launch_gift_2026` 1 个月 Plus：首次执行时固定 `settings.launch_gift_cutoff`，只选普通/正常/非测试邮箱且注册早于 cutoff 的账号，按批次幂等，支持 dry-run 预览与执行审计；新用户注册赠送 `register_gift_2026` 1 个月 Starter，**仅 `membership_enabled=1` 时生效**，注册成功后事务外调用、失败只记日志；管理员/封禁/测试邮箱排除）、`membership_report.rs`（商业统计 `BusinessStats`、租户有效档位映射、订单搜索、待认领流水列表、兑换码列表与汇总）。新增接口（桌面 App，需登录）：`POST /api/app/membership/redeem/preview`（只读校验并返回 `RedeemPreview`，不消费兑换码）、`POST /api/app/membership/redeem`（同形返回，事务内条件更新防双花，失败按租户限流 8 次/15 分钟）、`GET /api/app/notices`、`POST /api/app/notices/{id}/read`、`POST /api/app/notices/read-all`；`GET /api/app/membership` 响应追加 `subscription_source` / `subscription_source_ref` / `first_purchase_used` / `alipay_qr`（原有字段不变）；`/api/app/dashboard` 追加 `membership`（与 `/api/app/membership` 同形）与 `unread_notices`；`/api/meta` 追加 `membership: true`。新增管理员接口（均 `require_admin`，复用 `membership_ops` 事务与审计）：`GET|POST /api/app/admin/membership/codes`、`POST /api/app/admin/membership/codes/disable`、`POST /api/app/admin/membership/grants`、`POST /api/app/admin/membership/launch-gift`、`POST /api/app/admin/membership/settings`、`GET /api/app/admin/billing/orders`（`q` 按订单号/邮箱/状态过滤）、`GET /api/app/admin/billing/unmatched`、`POST /api/app/admin/billing/unmatched/{id}/link`、`POST /api/app/admin/billing/unmatched/{id}/ignore`、`POST /api/app/admin/billing/orders/{no}/refund`；管理概览 `AdminOverview` 追加 `membership_enabled` / `business` / `launch_gift`，租户对象追加 `plan` / `tier` / `current_period_end`。配额超限改为结构化错误：`QuotaExceeded{code, error, used, limit, required_tier}`（`cloud_task_limit_reached` / `cloud_account_limit_reached` / `quota_check_failed`），凭据超额接口返回完整 JSON，快照接口仍只回 `{"error": 文案}`；拒绝文案写明可删除或升级。修复首购资格：过期未支付的 `price_kind='first'` 订单释放 `first_purchase`，用户取消待支付订单 `cancel_order` 同样释放（已支付/已退款不恢复）。新增环境变量 `TIMERBOX_ALIPAY_QR_IMAGE`（收款码图片路径 png/jpg/webp 或 data URL，≤512 KB，读入 `Config.alipay_qr`，读取失败/超限启动报错）。`billing::process_transaction` 支付成功后写站内通知，`billing` worker 每次执行先做到期提醒同步。新增审计动作中文名。旧客户端兼容（新字段均可选、新路由仅新增）；**先部署云端再发桌面端**；`membership_enabled` 默认仍关闭。
- 新增云端自带的模型服务（`web_ai.rs`）：`POST /api/device/ai/chat/completions` 用设备令牌鉴权，把桌面端「AI 管家」的模型请求转发给上游（默认 Agnes AI）。上游密钥只放在服务器的环境变量里，安装包中没有秘密，用户不必自己配置。请求体只放行 `messages` / `tools` / `tool_choice` / `max_tokens` / `temperature`，模型名一律换成 `TIMERBOX_AI_MODEL`，`stream` 强制为 false、`max_tokens` 封顶 4096；这条路由的请求体上限单独放到 256 KiB（全局仍是 64 KiB）。上游 400–422 原样透传（桌面端靠它判断认不认 `tools`），上游鉴权失败与 5xx 回 502、超时回 504，任何响应都不含上游密钥。额度按账号计，每天 `TIMERBOX_AI_DAILY_LIMIT` 次（默认 300，0 不限），内存计数、重启清零，超额回 429。`/api/meta` 在配了上游密钥时多一个 `ai` 字段（模型名与每日额度）。对话内容只在内存里转发，不落库、不写日志；审计只在额度用完（`ai.limit`）和上游出错（`ai.relay_failed`）时记录。新增环境变量 `TIMERBOX_AI_UPSTREAM_KEY`（不配则接口不存在、`meta` 无 `ai`）、`TIMERBOX_AI_UPSTREAM_BASE`、`TIMERBOX_AI_MODEL`、`TIMERBOX_AI_DAILY_LIMIT`；无迁移、无新依赖。无 API 版本与快照协议变化，旧客户端完全兼容；桌面端需升级后才会使用，**先部署云端再发桌面端**。
- 会员体系第三刀：新增 `membership_ops.rs` 运营动作（兑换码批次生成/停用/兑换——原码只展示一次、库里只存 sha256 摘要、同码单次、同用户重试幂等返回原结果、同用户经兑换码累计 ≤365 天；赠送/补偿批次 `grant_batch` 按 `(batch_key, tenant_id)` 幂等、重跑跳过、同套餐顺延；`link_unmatched` 人工关联待认领流水到订单必须填原因且金额精确一致、走统一结算事务并记审计；`ignore_unmatched` 写原因；`record_refund` 人工退款登记，同订单只登记一次、首购资格不恢复、记 `membership_events(kind=refund)`）。全部为库内函数，暂未挂 HTTP 路由（管理端页面与桌面端接口随下一刀接入）。
- 会员体系第二刀：新增 `billing.rs`（价格表与周期折扣：月/季 95 折/半年 9 折/年 8 折、首购特价 0.99–6.9 元仅首单月付、自然月月末截断；支付宝 `alipay.data.bill.accountlog.query` RSA2 请求签名与响应验签（按响应值对象原文截取验签）、`page_size=200` 分页；订单 15 分钟过期、同窗口未关闭订单应付金额唯一偏移；查账只认 `direction=收入` 腿，按 `(channel, trade_no)` 去重；命中后同事务标记 paid + 写 `payment_events` + 结算订阅 + 写 `membership_events`；过期后到账/金额不符/金额冲突进 `billing_unmatched_transactions` 待认领；`grant_subscription` 统一发放入口供赠送/兑换码/推荐/补偿复用）。新增接口（桌面 App，需登录）：`GET /api/app/membership/plans`、`GET /api/app/membership`（状态/额度/用量）、`POST /api/app/billing/orders`（服务端算价，幂等键）、`GET /api/app/billing/orders`、`GET /api/app/billing/orders/{no}`、`POST /api/app/billing/orders/{no}/cancel`；均属新增路由，旧客户端不受影响。新增后台 worker `billing`（每 30 秒：过期关闭 + 仅在有 pending 订单时调支付宝查账；未配 `TIMERBOX_ALIPAY_*` 环境变量时静默跳过）。依赖新增 `rsa = 0.9`（已在 Cargo.lock 内，离线可编译）。无 API 版本与快照协议变化。
- 会员体系第一刀（方案见 `docs/云端付费会员制方案.md`）：新增迁移 `0019_membership.sql`（只追加，建 `membership_plans` / `subscriptions` / `membership_events` / `billing_orders` / `payment_events` / `billing_unmatched_transactions` / `billing_refunds` / `cloud_usage_reservations` / `membership_grants` / `membership_codes` / `membership_code_redemptions` 共 11 张空表，旧镜像不认识、回滚无需处理）与 `0020_legacy_plans.sql`（把旧 `plan='pro'` → `legacy_pro`、`plan='invite'` → `legacy_invite` 并写审计，可重跑，避免与新档位 `pro` 撞名；**旧镜像遇未知 plan 会落入宽松默认，必须先部署新镜像再执行本迁移**）。新增 `membership.rs`：五档 Free / Starter / Plus / Pro / Max + 历史档额度（Free 1 任务/3 账号/30 次/日；Plus 15/20/200；Pro 40/50/400；Max 100/100/800；legacy_pro 50/20/300；legacy_invite 100/50/500），有效档位 = `tenants.plan` 与有效订阅中较高者，未知套餐一律按 Free 不授予高额度。`quota.rs` 的 `for_tenant`/`check_tasks`/`check_credentials` 改为走 `membership::effective_limits_in`。新增开关 `settings.membership_enabled`（默认关）：关闭时 Free 沿用旧额度 10 任务/5 凭据，避免免费档收紧在首发赠送上线前先伤存量用户；打开后按 1/3/30 生效（发布时随首发赠送一起开）。新注册与邀请注册默认档从 `invite` 改为 `free`（历史档仅由迁移产生）。无 API / 快照协议变化，旧客户端兼容。
- 新增 MiniMax Code 后台签到（站点标识 `minimax`、任务 `minimax-checkin`、凭据 `minimax-access`）：OAuth 2.0 设备授权双令牌（access 短期 + refresh 轮换），签到请求带 `x-timestamp` / `x-signature` / `yy` 签名头；执行前主动续期，凭据未记录过期时间时首次 401 自动续期后重试一次并整份写回，续期失败判「需重新授权」。每日 400 积分，连签第 4/7 天各 +1000（30 天过期），奖励只认领取回执 `claim_result=1` 的 `points`；空面板/今日状态未知按「结果待核实」不提交。与既有站点同构走统一凭据校验与执行分发，无 API 版本与快照协议变化，旧客户端完全兼容。
- 移除「简直了」（jianzhile）站点支持：站点枚举、kind、凭据类型、后台签到形状（`success/data`、`New-Api-User` 头）与相关测试全部删除。站点 2026-12-19 实测 apex 443/80 超时、www 502，直连/代理/线上服务器均不可用（详见 `docs/已下线站点.md`）。兼容兜底：旧桌面端快照里残留的 `jianzhile-checkin` 任务会被忽略而不拒收整份快照（同时结束其交接）；已进队列的该类作业显式失败，不再落入刷步分支；快照与作业两处均有单测守卫。无 API 版本与快照协议变化，其余站点不受影响。

## 0.9.0

- 设备拉取执行结果（`/api/device/runs`）补齐 `detail`（失败/待核实/待授权的真实原因）、`account`（执行时账号标签）两个只读字段，均为 `runs` 表已有列，无迁移、无快照协议变化；旧桌面端忽略未知字段，完全兼容。桌面端据此在执行日志里直接显示云端失败原因（不用再去云端网页看），并把 `skipped`（按任务规则跳过）识别为「已跳过」而非失败；旧云端不返回 `detail` 时仍退回原有通用说明。
- Zepp 登录/续取被上游限流（HTTP 429）时对外原因改成「被上游限流（HTTP 429），稍后按冷却时间自动重试」，不再把 `登录异常: HTTP 429 Too Many Requests` 原始串直接给用户看；退避与出口冷却行为不变。

## 0.8.1

- Zepp 刷步新增登录令牌缓存：完整登录成功后把 `app_token` / `user_id` 用租户派生密钥加密存入新表 `zepp_tokens`（按租户、设备、凭据主体隔离），后续刷步直接复用；查设备或提交失败判定缓存失效时清掉缓存、重新完整登录并重跑一次。凭据更新 / 撤销、设备吊销、租户注销随外键或显式删除清理缓存，密钥轮换一并重封（解不开的缓存直接丢弃，下次重新登录）。新增迁移 `0017_zepp_tokens.sql`（只追加新表，旧镜像不读它，回滚无需处理）。目的是减少对 Zepp 登录接口的调用次数——上游按出口 IP 累计登录次数限流，同机所有租户共用出口。
- Zepp 刷步缓存令牌续取：缓存里补存登录第二步返回的 `login_token`；当缓存的 `app_token` 失效（查设备或提交被拒）时，先用 `login_token` 调轻量接口 `/v1/client/app_tokens` 换新 `app_token`（不经过按出口 IP 严格限流的密码登录接口），续不到才回退完整登录。旧缓存缺 `login_token` 按缺失处理（下次完整登录补齐），复用现有 `zepp_tokens` 表、无新迁移、无 API/快照协议变化。
- Zepp 登录收到 HTTP 429 时按限流退避：尊重 `Retry-After`（只认秒数写法），下限 1 小时（原固定 30 分钟会继续撞限流窗口）、上限 3 小时；同时触发当前出口的 Zepp 登录冷却（进程内存态，登录成功即解除），冷却期内走同一出口的其它 Zepp 作业直接排后重试，不再各自发登录请求。第二步客户端登录的 429 同样处理；其它登录错误保持原有 30 分钟重试，密码被拒仍为「需要重新授权」。
- Zepp 出站出口池：可经环境变量 `TIMERBOX_ZEPP_EGRESSES`（JSON 数组，如 `[{"id":"vps1","proxy_url":"socks5h://user:pass@1.2.3.4:1080"}]`）追加 `socks5/socks5h/http/https` 代理出口；不配置时只有 `direct` 本机直连，行为与之前一致（不写绑定表）。配置多个出口后，每个刷步账号首次执行时按 `(租户, 设备, 凭据主体)` 稳定散列绑定到一个出口并存入新表 `zepp_egress_bindings`（新增迁移 `0018_zepp_egress_bindings.sql`），之后固定不变，换 IP 不会触发上游风控；出口从配置删除时自动改绑。登录、令牌续取、刷步全部经该出口发出；代理不可用时只按重试排后，**绝不静默回退直连**（防止代理故障把流量瞬间灌回共享 IP）。冷却与登录互斥按出口隔离：一个出口 429 不影响其它出口。代理地址与账号密码只从环境变量读、不进库、不进日志；管理概览新增只读字段 `zepp_egresses`（id、类型、脱敏目标、绑定账号数、冷却剩余秒数），`/admin/ops` 运维页新增只读的「Zepp 出站出口」区块，`/metrics` 新增 `timerbox_zepp_egress_accounts{egress=...}`。无 API 版本与快照协议变化。
- WorkBuddy / 星驰授权失效时先续期再重试：凭据未记录 `expires_at`（旧格式或上游没回过期时间）时首次请求若回 401，只要凭据带 `refresh_token` 就先自动续期并整份写回，再用新令牌重试一次；续期本身失败（refresh token 失效或被拒）才判「需重新授权」，原有主动续期路径与提示不变。无 API 版本与快照协议变化。
- 无 API 版本与快照协议变化，旧客户端完全兼容。

## 0.8.0

- 刷步目标策略扩展：凭据 payload 新增 `step_mode`（`range`/`fixed`/`segments`/`incremental`）、`fixed_step`、`segments`、`ramp_floor_pct`、`ramp_end`、`daily_cap`、`inc_min`/`inc_max`、`keep_higher`、`readback_retries`/`readback_interval_secs`、`repost_on_mismatch`、`device_id`、`min_gap_mins`、`daily_swing_pct`、`daily_goal`、`stagger_mins`；缺少或类型不对的字段回落旧默认并记告警，旧客户端 payload 行为逐字节不变。执行按任务时区与时间表决策：固定/分段/区间折算、单日上限截断与跳过、只增不减追加、每日递增与今日目标等分自愈（读不到现值不盲写）、回读重试与补写一次、指定设备不存在不回退、最小间隔不足跳过；按规则跳过写 `skipped` 运行记录且不算失败、不发失败通知。快照协议 `SNAPSHOT_SCHEMA` 3→4（新增 `supports_step_modes()` 能力位，仅用于新客户端协商）；客户端随机延迟上限同步放宽到 120 分钟。无数据迁移，旧客户端连新服务端完全兼容。
- 执行读数的余额文案统一显示：AgentRouter 的今日到账、本月、累计与剩余美元金额固定两位小数（如 USD 25.00），与桌面端一致；仅格式化，存储不变。

## 0.7.0

- WorkBuddy 积分余额：签到/已签时额外只读调用 `POST /billing/meter/get-user-resource-summary`（路径不带 `/v2`），按 `data.Packages[].CycleRemainCapacity` 求和得到剩余积分（与 App 顶部一致）；带 `enterpriseId` 的企业账号改调 `/v2/billing/meter/get-enterprise-user-usage` 取 `limitNum - credit`。结果写入运行读数的 `balance.credits`（`remaining` + 读取时间 `at`），读不到时不影响签到结论；执行详情、看板、桌面端账号资产都显示「剩余 N 积分」。旧记录没有该字段，旧客户端忽略即可；无迁移，不改 API 版本与快照协议。
- 区分开放注册与邀请注册：管理页「用户与租户」表和用户报表新增「注册来源」列（开放注册 / 邀请注册 / 管理员创建，由已用邀请码、免费套餐、管理员身份与开放注册审计派生，不落库、无迁移）；邀请注册补写 `tenant.join` 审计（详情只留邀请码前 4 位并带邀请人邮箱）；登录页在开放注册时同时提示邀请链接入口。管理概览接口的租户对象新增 `source` 与 `source_label`，旧客户端忽略即可；`closed` 仍不拦 `/join`。
- 展示层统一中文与北京时间：网页看板/设备/通知/账号/管理总览/运维/报表的状态、结论、任务类型、触发方式、通知级别、后台循环名、审计动作与旧审计详情里的英文枚举都翻译成中文（存储与接口编码不变）；所有页面、管理统计、14 天趋势、今日站点用量和报表筛选日期统一按北京时间（UTC+8）日切，报表表头不再标 UTC，筛选改成中文下拉；通知失败原因显示中文摘要并折叠保留原始错误；看板与设备页的任务列优先显示任务中文名。管理概览与桌面端 `runs`/`jobs` 接口在原有字段旁新增 `*_label` 字段（`registration_label`、`status_label`、`label`、`action_label`、`detail_label`、`outcome_label`、`trigger_label`、`kind_label`），旧客户端忽略即可。无迁移，不改 API 版本与快照协议，旧客户端兼容。
- 新增自助找回密码：桌面端接口 `POST /api/app/password/code` 与 `POST /api/app/password/reset`（邮箱验证码 10 分钟有效、错 5 次作废），改密后吊销该账号全部会话并直接返回新会话；未注册或已停用的邮箱发码同样返回成功但不发信，不泄露账号是否存在；沿用注册的按邮箱/按 IP 限流与全站 24 小时 90 封发信配额，且不受注册开关影响。注册发码文案改为明确「验证码已发送」并提示检查垃圾邮件与已注册去登录；桌面端注册接口不再要求确认密码（旧客户端传了仍校验一致），网页注册表单不变。无迁移，不改 API 版本与快照协议，旧客户端兼容。
- 运维脚本：`ops/backup.py` 在未设置 `TIMERBOX_BACKUP_KEY` 环境变量时回退读取 `/etc/timerbox/backup.env`（与定时备份共用同一份密钥），缺少密钥时直接报「未设置」而不是格式错误；从 root shell 直接运行 `ops/release.py switch` 或 `ops/backup.py --drill` 无需再手动 source。无迁移，不改服务行为。
- 排查日志：执行链路补结构化日志（只记标识、不记凭据）——领取作业（job/tenant/task/day/slot/trigger/scheduled_at/run_at/attempt）、作业结束（status/outcome/耗时/detail）、规划阶段跳过与补跑原因（handoff 本地已执行、手动触发已占、今日配额用完、计划解析失败）、跳过失效作业、僵死作业回收；`docker-compose.yml` 的 app 容器日志驱动从 `json-file` 改为 `journald`，日志落到宿主机持久化 journal，发版重建容器不再清空。无迁移，不改 API 版本与快照协议。

## 0.6.1

- 全站注册验证码配额从「每小时 30 封」改为「24 小时 90 封」，与 Resend 免费计划的 100 封/天上限对上，避免打满后所有人的验证码都发不出去；单邮箱 15 分钟 5 次与按 IP 15 分钟 10 次的限流不变，无迁移，不改 API 版本与快照协议。

## 0.6.0

- 客户端支持自助注册：新增 `POST /api/app/register/code` 与 `POST /api/app/register`，`/api/meta` 的 `registration` 改为读实时设置并新增 `register_open`。发码新增按 IP 限流（15 分钟 10 次），发信失败会回滚已占的配额与验证码记录；仍受原有全站小时配额约束。仅开放注册时可注册 free 套餐，旧客户端忽略新字段、旧服务端无该字段时客户端不显示注册入口；不改 API 版本与快照协议。
- 登录失败缓存增加容量上限；注册邮件全站小时配额改为数据库事务预留，避免并发绕过。新增迁移 `0016_registration_mail_quota.sql`，只追加配额记录表。
- 新生成的云端备份使用独立密钥进行 AES-256-GCM 认证加密，旧 `.db.gz` 备份仍可恢复；运维需安装备份加密依赖并安全保管 `TIMERBOX_BACKUP_KEY`。
- 管理员趋势明细支持读屏逐项读取，管理页面时间统一显示 UTC。
- 桌面管理员首次加载失败可重试，错误通知可由读屏及时播报；账号必填项使用原生校验，账号和日志搜索无结果时可快速恢复。
- 兼容旧客户端与现有业务数据；备份文件扩展名改为 `.db.gz.enc`，部署环境需提供固定备份密钥。
- 云端刷步支持自动绑定测试设备：账号从未绑定过设备时，按凭据里的 `auto_bind`（缺省开启）自动绑定一个虚拟测试设备并回读确认，否则华米会拦截向微信/支付宝的同步。旧客户端上传的凭据没有该字段，按开启处理；无需迁移。
- 管理员可以在运营页给普通用户指定新密码或生成随机临时密码（只显示一次，服务端只存 hash），自己的密码则在「运维 → 账号安全」验旧密码后修改；忘记密码用事先生成的恢复码在登录页重置（线上未配置发信邮箱，不发邮件链接）。改密会吊销该账号全部网页会话，设备令牌不受影响；审计只记动作、不记明文。网页与桌面管理接口共用同一套校验，无新增迁移，不改 API 版本与快照协议。
- 注册新增「确认密码」：开放注册和邀请注册都要再输一次，留空或不一致时当场拒绝，不消耗验证码/邀请码也不建账号。两个密码都不回显、不落库、不进审计；无新增迁移，不改 API 版本与快照协议。
## 0.5.0

- 管理员总览新增用户、设备、云端任务、执行队列、后台循环健康与通知失败统计，并显示 14 天用户增长和执行趋势；指标通过可选 API 字段下发，旧客户端和旧服务继续兼容。未新增数据迁移，趋势仅基于数据库当前保留记录。
- 新增管理端分页报表（用户、设备、任务、执行、作业、通知、审计），只输出展示字段；网页管理端与桌面端管理分区同步展示，字段保持向后兼容。

## 0.4.0

- 修复用户刚授权完就报「授权不可用」的问题：`needs_refresh` 原规则是「没记过期时间就先拿现有令牌试」，但刚贴完续期令牌时 `token` 本来就是空的、`expires_at` 还是 0，试的是空串，必然 401。上层把 401 映射成「授权不可用，请更新访问令牌」并引导重新授权，而重新授权结果相同。现在可续期但没有可用 access 时直接续期。真机表现：修复前 `elapsed_ms=2`（本地判死，未发请求），修复后 `elapsed_ms=5315`（走完续期与状态查询）。
- 新增设备端凭据回读接口 `GET /api/device/credentials/{kind}/{subject}`：只对**本设备**、**后台签到类**凭据开放，返回解密后的载荷，并记 `credential.read` 审计（不记内容）。用途是任务从云端切回本机时接回被续期轮换过的令牌 —— 星驰的 `refresh_token` 一用即作废，不取回来本机那份已失效，切回后第一次签到必然 401。站点会话类（浏览器 Cookie）不在可回读范围内，直接 403；跨设备/跨租户一律 404，不区分「不存在」与「不是你的」。
- 修复星驰 API 授权必然过期的问题：它是 sub2api（不是 New API），**没有长期访问令牌**，只有短期 `access_token` + 滚动 `refresh_token`。原先让用户手填「面板访问令牌」，绑定那一刻验证能过，几小时后签到必然 401。现在改为收一次续期令牌，执行前自动续期（`POST /api/v1/auth/refresh`，请求体 `{"refresh_token"}`），续期后整份写回凭据（上游会轮换 refresh 令牌）。
- 修复 WorkBuddy 与星驰的 uid 校验：WorkBuddy 的 `uid` 是 UUID 形态（`2d708ec3-…`），早期按 `New-Api-User` 的经验要求纯数字，导致所有正常账号登录成功后都报「没有可用的用户 ID」，一个账号也加不进来。
- 星驰凭据校验接受双令牌（`token` + `refresh_token` + `expires_at` + `login`），只有 `token` 的旧格式继续放行，过期后提示重新授权。
- 新增桌面 App 管理员 JSON 接口 `/api/app/admin/*`：管理概览、生成邀请码、租户封禁/解封、注册方式、站点配额与密钥轮换，与网页管理端共用同一套校验、审计与权限规则。
- `/api/app/dashboard` 增加可选字段 `admin_api: true`，供新客户端判断是否展示管理入口；旧客户端忽略该字段，不改 API 版本与快照协议，无数据库迁移。

## 0.3.0

- WorkBuddy 签到补上计费接口要求的身份头（`X-User-Id` / `X-Domain` / 桌面 UA），修复只带 `Authorization` 被判未登录的问题。
- 新增 WorkBuddy 国内版与国际版两个站点；两版的登录域、计费域与平台标识各自独立。
- 执行前按需刷新访问令牌，刷新结果整份写回凭据（上游会轮换 refresh 令牌）。
- 凭据校验接受完整登录凭据（`token`+`uid`+`domain`+`refresh_token`），旧版只有 `token` 的凭据仍可上传，执行时提示重新登录。
- 新增账号密码直连：AgentRouter 与简直了登录不再需要用户找访问令牌；支持「换长期令牌」与「保存密码」两种策略。
- 新增简直了站点（标准 New API）：`success`/`data` 形状与 `New-Api-User` 头。
- 快照协议升至 3：刷步任务新增可选 `zepp_account_id`，凭据按任务绑定账号分存，同一设备可为多个 Zepp 账号分别托管云端刷步；同一账号桌面端限制只能有一条云端刷步任务。旧客户端与旧任务缺省该字段时继续落到 `default` 凭据。
- 新增迁移 `0015_zepp_accounts.sql`：为 `tasks` 增加带默认空串的 `zepp_account_id`，并重建计划变更触发器，使换绑账号会清理未开始的排队作业。旧镜像不识别该迁移，版本切换工具的回滚校验会拒绝（迁移清单不一致），回滚前需按备份恢复或部署兼容版本。

## 0.2.1

- 运行镜像构建支持可选 `APT_MIRROR` 构建参数（仅国内部署机按需传入，默认源不变），apt 增加超时与重试，避免部署机上 `apt-get update` 卡在 `deb.debian.org` 下载。

## 0.2.0

- 管理页和客户端可查看云端版本、构建时间、提交号和协议兼容信息。
- 支持按镜像切换版本，切换前检查数据库迁移，切换后核对服务健康和版本。
- 后台任务增加运行监测和停机收尾，备份增加隔离恢复校验。
- 保持 API 1 和快照协议 2，已有数据沿用原迁移记录。

## 0.1.0

- 提供多租户、任务同步、云端执行、通知与管理看板。
