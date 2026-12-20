-- 管理员暂停 / 恢复单个会员权益（方案 §5.1 / §10）。
--
-- `subscriptions.suspended_by_admin = 1` 标记由管理员暂停的订阅：管理员恢复只恢复这些订阅，
-- 不会误恢复推荐反作弊撤销的奖励（同样使用 `status='suspended'`，但该标记为 0）。
-- `suspended_at` / `suspend_note` 记录暂停时间与原因，供会员中心展示与排查。
-- 只追加列，不修改旧列语义；旧镜像不认识这些列，照常运行。

ALTER TABLE subscriptions ADD COLUMN suspended_by_admin INTEGER NOT NULL DEFAULT 0;
ALTER TABLE subscriptions ADD COLUMN suspended_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE subscriptions ADD COLUMN suspend_note TEXT NOT NULL DEFAULT '';
