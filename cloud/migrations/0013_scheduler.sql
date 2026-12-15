-- 0 等待规划，NULL 表示没有可执行的时间点，其他值为实际触发的 UTC 秒。
ALTER TABLE tasks ADD COLUMN next_run_at INTEGER DEFAULT 0;
ALTER TABLE tasks ADD COLUMN schedule_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE cloud_jobs ADD COLUMN schedule_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE cloud_jobs ADD COLUMN scheduled_at INTEGER NOT NULL DEFAULT 0;

-- 旧索引会让 SQLite 为 min(next_run_at) 遍历全部启用任务。
DROP INDEX IF EXISTS tasks_cloud_due;
CREATE INDEX tasks_due_cloud ON tasks(next_run_at, id)
WHERE executor = 'cloud' AND enabled = 1 AND device_id IS NOT NULL
  AND next_run_at IS NOT NULL;

-- 快照重复上传或只改名称时保留已经抽好的随机延迟。
CREATE TRIGGER tasks_schedule_changed
AFTER UPDATE OF schedule_json, enabled, executor, tenant_id, device_id, local_id,
                timezone, kind, connection_local_id, cloud_capable ON tasks
WHEN OLD.schedule_json IS NOT NEW.schedule_json OR OLD.enabled IS NOT NEW.enabled
  OR OLD.executor IS NOT NEW.executor OR OLD.tenant_id IS NOT NEW.tenant_id
  OR OLD.device_id IS NOT NEW.device_id OR OLD.local_id IS NOT NEW.local_id
  OR OLD.timezone IS NOT NEW.timezone OR OLD.kind IS NOT NEW.kind
  OR OLD.connection_local_id IS NOT NEW.connection_local_id
  OR OLD.cloud_capable IS NOT NEW.cloud_capable
BEGIN
    -- 旧计划未发出的排队作业不能占住原时点和配额。保留在途、重试和已结算记录。
    DELETE FROM cloud_jobs WHERE tenant_id = OLD.tenant_id AND device_id = OLD.device_id
      AND task_local_id = OLD.local_id AND status = 'queued' AND attempts = 0
      AND started_at IS NULL;
    UPDATE tasks SET next_run_at = 0, schedule_version = OLD.schedule_version + 1
    WHERE id = NEW.id;
END;

-- 封禁时调度器会搁置到期任务，解封后重新检查当天是否需要补跑。
CREATE TRIGGER tasks_schedule_reactivate
AFTER UPDATE OF status ON tenants
WHEN OLD.status IS NOT NEW.status AND NEW.status = 'active'
BEGIN
    UPDATE tasks SET next_run_at = 0
    WHERE tenant_id = NEW.id AND executor = 'cloud' AND next_run_at IS NULL;
END;

-- 撤掉当天作业会释放对应时点。排除历史清理，避免扰动后续计划。
CREATE TRIGGER tasks_schedule_released
AFTER DELETE ON cloud_jobs
WHEN OLD.business_day BETWEEN date('now', '-1 day') AND date('now', '+1 day')
BEGIN
    UPDATE tasks SET next_run_at = 0
    WHERE tenant_id = OLD.tenant_id AND device_id = OLD.device_id
      AND local_id = OLD.task_local_id AND executor = 'cloud';
END;
