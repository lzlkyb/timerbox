-- 每站只保留当前计数窗口。升级当天沿用旧口径，避免重置已用额度。
CREATE TABLE site_daily_usage (
    site TEXT PRIMARY KEY NOT NULL,
    day TEXT NOT NULL,
    used INTEGER NOT NULL
);
INSERT INTO site_daily_usage (site, day, used)
SELECT site, date('now'), count(*) FROM runs
WHERE site IS NOT NULL AND created_at >= unixepoch('now', 'start of day')
GROUP BY site;

-- 旧库可能已有多条同键的已发送记录，保留历史和原有排队唯一索引。
CREATE INDEX notifications_dedup ON notifications(tenant_id, dedup, status);
