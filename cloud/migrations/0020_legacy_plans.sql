-- 历史套餐迁移：旧 `plan='pro'`（预留档位 50 任务/20 凭据/300 次/日）与 `plan='invite'`（最宽松档）
-- 必须在新档位编码 `pro`（畅享版，40 任务/50 账号/400 次/日）生效前迁走，否则新旧同名混用。
--
-- 只追加、可重复执行（UPDATE ... WHERE plan = 'pro' 幂等）；旧镜像不认识新值，
-- 遇未知 plan 会走宽松默认分支——所以在老镜像上线前必须先部署新镜像并执行本迁移。
-- 迁移同时写一条审计，便于回溯名单。

UPDATE tenants SET plan = 'legacy_pro' WHERE plan = 'pro';
UPDATE tenants SET plan = 'legacy_invite' WHERE plan = 'invite';

INSERT INTO audit (tenant_id, at, actor, action, detail)
SELECT id, CAST(strftime('%s','now') AS INTEGER), 'system:migration',
       'membership.migrate_legacy',
       'plan ' || plan || ' → legacy（历史权益永久保留）'
FROM tenants
WHERE plan IN ('legacy_pro', 'legacy_invite')
  AND NOT EXISTS (
    SELECT 1 FROM audit a WHERE a.tenant_id = tenants.id AND a.action = 'membership.migrate_legacy'
  );

-- 清空旧档位标记后的检查不需要额外索引：按 plan 过滤的租户量很小。
