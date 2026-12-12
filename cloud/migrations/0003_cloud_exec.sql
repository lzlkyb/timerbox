-- 云端执行：任务时区、作业队列、凭据展示元数据。
--
-- 一个任务在一个业务日只有一个作业（唯一索引兜底），宕机重启后到点的作业会补上。
-- 凭据表的 label/origin 是给人看的，不是秘密；密文仍然只在 ciphertext 里。

ALTER TABLE tasks ADD COLUMN timezone TEXT NOT NULL DEFAULT 'Asia/Shanghai';

CREATE TABLE cloud_jobs (
    id            TEXT    PRIMARY KEY,
    tenant_id     INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    task_local_id TEXT    NOT NULL,
    kind          TEXT    NOT NULL,
    business_day  TEXT    NOT NULL,
    status        TEXT    NOT NULL DEFAULT 'queued', -- queued|running|done|failed|needs_auth|uncertain
    attempts      INTEGER NOT NULL DEFAULT 0,
    run_at        INTEGER NOT NULL,
    trigger       TEXT    NOT NULL DEFAULT 'schedule',
    detail        TEXT    NOT NULL DEFAULT '',
    updated_at    INTEGER NOT NULL
);
CREATE UNIQUE INDEX cloud_jobs_day ON cloud_jobs(tenant_id, task_local_id, business_day);
CREATE INDEX cloud_jobs_due ON cloud_jobs(status, run_at);

ALTER TABLE credentials ADD COLUMN label TEXT NOT NULL DEFAULT '';
ALTER TABLE credentials ADD COLUMN origin TEXT NOT NULL DEFAULT '';

CREATE INDEX runs_site_day ON runs(site, created_at);
CREATE INDEX claims_site_day ON claims(tenant_id, site, day);
