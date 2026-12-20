-- 每日执行额度预留的清理索引（方案 §4.2）：按租户 + 预留时间清理过期预留记录。
CREATE INDEX IF NOT EXISTS cloud_usage_reservations_reserved
    ON cloud_usage_reservations(reserved_at);
