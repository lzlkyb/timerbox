-- 调度每 30 秒扫一遍「由云端执行且启用」的任务（`executor = 'cloud' AND enabled = 1`）。
-- 任务表随租户与设备增长，局部索引只收这一小部分行，扫描不必带着全部本地任务走。
-- 加 IF NOT EXISTS 是为了和已有库上手工建过同名索引的情况兼容。
CREATE INDEX IF NOT EXISTS tasks_cloud_due
    ON tasks(executor, enabled)
    WHERE executor = 'cloud' AND enabled = 1;
