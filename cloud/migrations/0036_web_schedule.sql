-- NULL 表示跟随客户端。覆盖期间保留最近的客户端排期，任务删除或解绑时随行删除。
-- 旧服务不维护此列，回退后快照可能覆盖网页改时，且旧 SQLx 镜像可能拒绝未知迁移。
ALTER TABLE tasks ADD COLUMN web_source_schedule TEXT NULL;
