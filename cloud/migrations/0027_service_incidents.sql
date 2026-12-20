-- 系统故障补偿（方案 §3.12）：故障事件、补偿批次、受偿名单与结果记录。
--
-- 只追加，不改旧表。旧镜像不认识这些表，回滚照常运行。
-- 权益发放复用既有 `membership_grants`（按 (batch_key, tenant_id) 幂等，批标识
-- 固定为 `incident:{event_id}:{scope}`）与 `subscriptions(source='compensation')`，
-- 不新建权益表；这里只存事件、批次策略与名单/结果明细。

CREATE TABLE service_incidents (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    title           TEXT    NOT NULL,
    -- 影响范围：single 单用户 | regional 区域性部分用户 | global 大面积不可用 | severe 严重事件（单独方案）
    scope           TEXT    NOT NULL DEFAULT 'regional',
    -- 故障开始 / 恢复时间（Unix 秒）
    started_at      INTEGER NOT NULL,
    ended_at        INTEGER NOT NULL DEFAULT 0,
    -- 根因、恢复说明与负责人
    root_cause      TEXT    NOT NULL DEFAULT '',
    recovery_note   TEXT    NOT NULL DEFAULT '',
    owner           TEXT    NOT NULL DEFAULT '',
    -- 公开说明（发给用户的通知正文会引用）与内部备注
    public_note     TEXT    NOT NULL DEFAULT '',
    internal_note   TEXT    NOT NULL DEFAULT '',
    -- open 处理中 | resolved 已恢复 | closed 已关闭
    status          TEXT    NOT NULL DEFAULT 'open',
    -- 创建时固定的补偿策略摘要（档位/天数或月数/规则说明），后续改批次不改事件
    policy          TEXT    NOT NULL DEFAULT '',
    created_by      TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX service_incidents_scope ON service_incidents(scope, started_at DESC);

-- 补偿批次：一次事件可因不同受影响套餐建多个批次（Max 故障补 Max、免费用户补 Starter）。
CREATE TABLE service_incident_batches (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    incident_id     INTEGER NOT NULL REFERENCES service_incidents(id) ON DELETE CASCADE,
    -- 批次唯一标识：incident:{event_id}:{scope}:{seq}；三端重跑不重复加时长
    batch_key       TEXT    NOT NULL UNIQUE,
    -- 补偿档位与时长（二选一：months > 0 用自然月，否则用固定天）
    tier            TEXT    NOT NULL,
    days            INTEGER NOT NULL DEFAULT 0,
    months          INTEGER NOT NULL DEFAULT 0,
    -- 一次性批（同一事件只建一个批）：事件级唯一序列；手工单用户补偿 scope='manual' 不占批
    scope           TEXT    NOT NULL DEFAULT 'all',
    -- 公开说明（发给用户）与内部原因
    public_note     TEXT    NOT NULL DEFAULT '',
    reason          TEXT    NOT NULL DEFAULT '',
    -- 名单摘要（人数 + sha256 前 16 位，用于二次确认与审计）
    summary         TEXT    NOT NULL DEFAULT '',
    policy_version  TEXT    NOT NULL DEFAULT 'v1',
    -- open 待处理 | running 发放中 | done 全部成功 | partial 部分失败
    status          TEXT    NOT NULL DEFAULT 'open',
    created_by      TEXT    NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX service_incident_batches_incident ON service_incident_batches(incident_id, id);

-- 批次名单与逐户结果：同批同户唯一，重试只更新失败项。
CREATE TABLE service_incident_recipients (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id        INTEGER NOT NULL REFERENCES service_incident_batches(id) ON DELETE CASCADE,
    tenant_id       INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- 受影响时的套餐（仅作记录与审计，不改变实际补偿档位）
    affected_tier   TEXT    NOT NULL DEFAULT '',
    -- granted 已发放 | failed 发放失败（保留原因，可重试）
    status          TEXT    NOT NULL DEFAULT 'pending',
    error           TEXT    NOT NULL DEFAULT '',
    attempts        INTEGER NOT NULL DEFAULT 0,
    -- 权益区间与通知状态（通知已写 dedup 即视为已通知；已读看 user_notices.read_at）
    starts_at       INTEGER NOT NULL DEFAULT 0,
    ends_at         INTEGER NOT NULL DEFAULT 0,
    notified_at     INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (batch_id, tenant_id)
);
CREATE INDEX service_incident_recipients_batch ON service_incident_recipients(batch_id, status);
CREATE INDEX service_incident_recipients_tenant ON service_incident_recipients(tenant_id, created_at DESC);
