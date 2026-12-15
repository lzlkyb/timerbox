-- 保存领取时的限流维度，授权轮换不改变正在运行的作业占用的槽位。
ALTER TABLE credentials ADD COLUMN account_key TEXT;
ALTER TABLE cloud_jobs ADD COLUMN worker_site TEXT;
ALTER TABLE cloud_jobs ADD COLUMN worker_account TEXT;
ALTER TABLE cloud_jobs ADD COLUMN started_at INTEGER;
CREATE INDEX cloud_jobs_started ON cloud_jobs(started_at) WHERE started_at IS NOT NULL;
