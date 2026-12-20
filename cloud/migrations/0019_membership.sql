-- 会员体系第一批表：套餐定义、订阅、权益流水、配额预留、赠送批次、功能开关。
--
-- 只追加，不改旧表语义。旧镜像不认识这些表，回滚时照常运行；
-- 已发生的会员状态（订阅、赠送）不会因为回滚丢失，回滚镜像只是不读它们。
-- 旧 `tenants.plan` 保留兼容：新档位编码与旧值 `pro` 冲突，先迁移为 `legacy_pro`（见 migration 0020）。

-- 套餐定义：价格与额度随版本改，实施时以配置表为准，代码里只留默认种子。
CREATE TABLE membership_plans (
    tier            TEXT    PRIMARY KEY, -- free | starter | plus | pro | max（+ legacy_invite / legacy_pro）
    display_name    TEXT    NOT NULL,    -- 英文主名：Free / Starter / Plus / Pro / Max
    subtitle        TEXT    NOT NULL DEFAULT '', -- 中文旧名副标题：轻享版 / 个人版 / 畅享版 / 专业版
    monthly_price   INTEGER NOT NULL DEFAULT 0, -- 月付原价，单位：分
    -- 每日云端执行额度、任务数、账号数、绑定设备数、日志保留天数
    max_tasks       INTEGER NOT NULL DEFAULT 0,
    max_accounts    INTEGER NOT NULL DEFAULT 0,
    max_devices     INTEGER NOT NULL DEFAULT 0,
    daily_runs      INTEGER NOT NULL DEFAULT 0,
    log_retention_days INTEGER NOT NULL DEFAULT 0,
    allow_webhook   INTEGER NOT NULL DEFAULT 0,
    allow_batch     INTEGER NOT NULL DEFAULT 0,
    support_hours   INTEGER NOT NULL DEFAULT 0, -- 人工支持时效，0 = 无
    enabled         INTEGER NOT NULL DEFAULT 1,
    sort_order      INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL DEFAULT 0
);

-- 有效订阅：每个续费周期一行，队列语义（同套餐顺延、不同套餐排队）。
CREATE TABLE subscriptions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    tier            TEXT    NOT NULL,
    status          TEXT    NOT NULL DEFAULT 'active', -- active | expired | suspended | legacy
    source          TEXT    NOT NULL DEFAULT 'purchase', -- purchase | grant | code | referral | compensation | legacy
    source_ref      TEXT    NOT NULL DEFAULT '', -- 订单号 / 批次号 / 兑换码摘要 / 推荐关系
    starts_at       INTEGER NOT NULL,
    ends_at         INTEGER NOT NULL,
    created_at      INTEGER NOT NULL DEFAULT 0,
    cancelled_at    INTEGER,
    -- 同一来源只能结算一次：防止重复回调/重跑重复发放
    UNIQUE (tenant_id, source, source_ref)
);
CREATE INDEX subscriptions_tenant_end ON subscriptions(tenant_id, ends_at DESC);
CREATE INDEX subscriptions_tenant_status ON subscriptions(tenant_id, status);

-- 权益流水：所有会员时长变更的审计底账。
CREATE TABLE membership_events (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind            TEXT    NOT NULL, -- purchase | grant | code | referral | compensation | refund | expire | adjust | migrate
    tier            TEXT    NOT NULL DEFAULT '',
    days            INTEGER NOT NULL DEFAULT 0,
    order_no        TEXT    NOT NULL DEFAULT '',
    operator        TEXT    NOT NULL DEFAULT '',
    reason          TEXT    NOT NULL DEFAULT '',
    old_end_at      INTEGER,
    new_end_at      INTEGER,
    created_at      INTEGER NOT NULL
);
CREATE INDEX membership_events_tenant ON membership_events(tenant_id, created_at DESC);

-- 订单：金额用整数分保存；pay_cents 含唯一偏移（几分钱），用于个人收款码查账匹配。
CREATE TABLE billing_orders (
    order_no        TEXT    PRIMARY KEY,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    tier            TEXT    NOT NULL,
    months          INTEGER NOT NULL,           -- 1 | 3 | 6 | 12
    channel         TEXT    NOT NULL DEFAULT 'alipay_bill',
    list_price_cents  INTEGER NOT NULL,          -- 周期折后价（未含偏移）
    pay_cents       INTEGER NOT NULL,            -- 实际应付 = list_price_cents + 偏移
    price_kind      TEXT    NOT NULL DEFAULT 'regular', -- regular | first（首购特价）
    -- 首购资格用掉标记：无论之后是否退款都不恢复首购资格
    first_purchase  INTEGER NOT NULL DEFAULT 0,
    status          TEXT    NOT NULL DEFAULT 'pending', -- pending | paid | expired | cancelled | refunded
    idem_key        TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL,
    paid_at         INTEGER,
    pay_trade_no    TEXT    NOT NULL DEFAULT '', -- 命中的流水交易号
    price_version   TEXT    NOT NULL DEFAULT '',
    UNIQUE (tenant_id, idem_key)
);
CREATE INDEX billing_orders_pending ON billing_orders(status, created_at);
CREATE INDEX billing_orders_tenant ON billing_orders(tenant_id, created_at DESC);
CREATE UNIQUE INDEX billing_orders_trade ON billing_orders(pay_trade_no) WHERE pay_trade_no <> '';

-- 支付事件与已见流水：交易号唯一，重复轮询/重跑不重复处理。
CREATE TABLE payment_events (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    channel         TEXT    NOT NULL,
    trade_no        TEXT    NOT NULL,
    amount_cents    INTEGER NOT NULL,
    paid_at         TEXT    NOT NULL DEFAULT '',
    raw_hash        TEXT    NOT NULL DEFAULT '', -- 流水摘要哈希，不存原文
    outcome         TEXT    NOT NULL DEFAULT 'unmatched', -- matched | unmatched | duplicate | error
    order_no        TEXT    NOT NULL DEFAULT '',
    error           TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    UNIQUE (channel, trade_no)
);

-- 待认领流水：未匹配到订单、过期后到账、金额不符、重复付款都落这里，等管理员处理。
CREATE TABLE billing_unmatched_transactions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    channel         TEXT    NOT NULL DEFAULT 'alipay_bill',
    trade_no        TEXT    NOT NULL,
    amount_cents    INTEGER NOT NULL,
    trans_dt        TEXT    NOT NULL,
    other_account   TEXT    NOT NULL DEFAULT '',
    type_tag        TEXT    NOT NULL DEFAULT '',
    merchant_order_no TEXT  NOT NULL DEFAULT '',
    reason          TEXT    NOT NULL DEFAULT '', -- expired | amount_mismatch | duplicate | unknown
    status          TEXT    NOT NULL DEFAULT 'pending', -- pending | linked | ignored
    linked_order_no TEXT    NOT NULL DEFAULT '',
    note            TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (channel, trade_no)
);
CREATE INDEX billing_unmatched_status ON billing_unmatched_transactions(status, created_at DESC);

-- 退款单：首版人工转账，记录金额与权益调整。
CREATE TABLE billing_refunds (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    refund_no       TEXT    NOT NULL UNIQUE,
    order_no        TEXT    NOT NULL,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    amount_cents    INTEGER NOT NULL,
    channel_refund_no TEXT  NOT NULL DEFAULT '',
    status          TEXT    NOT NULL DEFAULT 'done', -- pending | done
    note            TEXT    NOT NULL DEFAULT '',
    operator        TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL
);

-- 每日执行额度预留：同一作业只预留一次、只释放一次（唯一约束防重复）。
CREATE TABLE cloud_usage_reservations (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id       INTEGER NOT NULL,
    job_id          TEXT    NOT NULL,
    day_start       INTEGER NOT NULL,
    day_end         INTEGER NOT NULL,
    reserved_at     INTEGER NOT NULL,
    released_at     INTEGER,
    UNIQUE (tenant_id, job_id)
);
CREATE INDEX cloud_usage_reservations_day ON cloud_usage_reservations(tenant_id, day_start);

-- 赠送/补偿批次：走同一个发放流水，按 (tenant, batch_key) 幂等。
CREATE TABLE membership_grants (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_key       TEXT    NOT NULL,      -- 批次标识：launch_gift_2026 / incident_xxx
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    tier            TEXT    NOT NULL,
    days            INTEGER NOT NULL DEFAULT 0,
    months          INTEGER NOT NULL DEFAULT 0,
    status          TEXT    NOT NULL DEFAULT 'granted', -- granted | failed
    reason          TEXT    NOT NULL DEFAULT '',
    operator        TEXT    NOT NULL DEFAULT '',
    starts_at       INTEGER NOT NULL DEFAULT 0,
    ends_at         INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    UNIQUE (batch_key, tenant_id)
);
CREATE INDEX membership_grants_tenant ON membership_grants(tenant_id, created_at DESC);

-- 兑换码：只存摘要，原码生成时展示一次。
CREATE TABLE membership_codes (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    code_hash       TEXT    NOT NULL UNIQUE,
    batch           TEXT    NOT NULL DEFAULT '',
    tier            TEXT    NOT NULL,
    days            INTEGER NOT NULL DEFAULT 0,
    months          INTEGER NOT NULL DEFAULT 0,
    expires_at      INTEGER NOT NULL DEFAULT 0,
    status          TEXT    NOT NULL DEFAULT 'unused', -- unused | used | disabled
    note            TEXT    NOT NULL DEFAULT '',
    created_by      TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    used_at         INTEGER,
    used_by         INTEGER
);
CREATE TABLE membership_code_redemptions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    code_id         INTEGER NOT NULL REFERENCES membership_codes(id) ON DELETE CASCADE,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    days            INTEGER NOT NULL DEFAULT 0,
    event_id        INTEGER,
    created_at      INTEGER NOT NULL,
    UNIQUE (code_id)
);
