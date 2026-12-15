-- 调度每 30 秒按业务日窗口预取已有槽位（`business_day >= ? AND business_day <= ?`）。
-- 原有索引都以 tenant_id 或 status 开头，business_day 不是最左列时会全表扫
-- cloud_jobs；保留 90 天 + 多租户后表会持续变大，单独建索引把每轮扫描限制在
-- 3 天窗口内。
CREATE INDEX cloud_jobs_business_day ON cloud_jobs(business_day);
