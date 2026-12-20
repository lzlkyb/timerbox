-- 权益计算观察模式（方案 §11 第一阶段）：开关关闭时记录新旧额度差异，只追加、按天去重。
-- 不保存任何凭据内容，仅记录租户、配额项与差异数值。
CREATE TABLE IF NOT EXISTS membership_shadow_diffs (
    day         TEXT    NOT NULL,              -- 北京时间自然日 YYYY-MM-DD
    scope       TEXT    NOT NULL,              -- cloud_tasks / cloud_accounts / daily_cloud_runs / ...
    tenant_id   INTEGER NOT NULL,
    old_limit   INTEGER NOT NULL,              -- 当前实际生效（开关关闭口径）
    new_limit   INTEGER NOT NULL,              -- 打开会员开关后将会生效的额度
    seen_at     INTEGER NOT NULL,
    PRIMARY KEY (day, scope, tenant_id)
);
CREATE INDEX IF NOT EXISTS membership_shadow_diffs_day
    ON membership_shadow_diffs(day, scope);
