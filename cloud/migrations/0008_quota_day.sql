-- 配额按业务日统计「当天新建」的作业。
--
-- 原来用 updated_at 计数：跨天被重试的旧作业 updated_at 会刷新，占掉新一天的名额。
-- 日界也改成按设备的业务时区算（见 cloud/src/quota.rs::day_window），不再是 UTC。
ALTER TABLE cloud_jobs ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
UPDATE cloud_jobs SET created_at = updated_at WHERE created_at = 0;
CREATE INDEX cloud_jobs_tenant_created ON cloud_jobs(tenant_id, created_at);
