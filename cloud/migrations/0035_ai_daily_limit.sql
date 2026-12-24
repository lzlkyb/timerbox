-- 会员权益：用「云端 AI 次数」替换「人工支持」（只追加列，旧镜像可安全回滚）。
--
-- 背景：人工支持只有展示字段、没有工单与 SLA 支撑；云端 AI 转发已有每日额度与响应头，
-- 按会员档位区分是方案 §3.2 预留的最后一项。`support_hours` 列保留不再读取，接口继续回 0
-- 给旧客户端兼容；新客户端读到 0 就不展示。
ALTER TABLE membership_plans ADD COLUMN ai_daily_limit INTEGER NOT NULL DEFAULT 0;

-- 已存在的库按档位回填一次（与 cloud/src/membership.rs 的 Limits 常量一致）；
-- 新库由 seed_plans 在写入时带上该列，ON CONFLICT DO NOTHING 不会覆盖这里。
UPDATE membership_plans SET ai_daily_limit = CASE tier
    WHEN 'free' THEN 30
    WHEN 'starter' THEN 80
    WHEN 'plus' THEN 200
    WHEN 'pro' THEN 400
    WHEN 'legacy_pro' THEN 300
    WHEN 'max' THEN 800
    WHEN 'legacy_invite' THEN 500
    ELSE 0
END;
