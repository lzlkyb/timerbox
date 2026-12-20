-- 会员到期降级（方案 §5.3）：超限任务暂停并让用户选择保留项。
--
-- `tasks.paused` / `paused_at`：会员到期（或档位下调）后，超出当前档位任务上限的
-- 云端任务由服务端暂停并记下时间；暂停只影响云端执行，任务镜像与凭据保留，
-- 用户选择保留项或续费后由服务端恢复（清空暂停标记）。
-- `tasks.keep`：到期前用户显式选择保留的云端任务（即使超过上限也优先保留）。
-- `tenants.expired_at` / `expired_tier`：最近一次到期记录（过期 30 天内续费保留配置）。
-- `membership_downgrades`：每个租户每个到期时间的降级检查记录（幂等去重）。
-- 只追加，不修改旧列语义；旧镜像不认识这些列，照常运行。

ALTER TABLE tasks ADD COLUMN paused INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN paused_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN keep INTEGER NOT NULL DEFAULT 0;

ALTER TABLE tenants ADD COLUMN expired_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tenants ADD COLUMN expired_tier TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS membership_downgrades (
    tenant_id   INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    tier        TEXT    NOT NULL,
    ends_at     INTEGER NOT NULL,
    action      TEXT    NOT NULL DEFAULT 'paused', -- paused | kept | none
    paused_ids  TEXT    NOT NULL DEFAULT '',
    checked_at  INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, ends_at)
);
