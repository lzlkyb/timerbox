-- 刷步任务绑定本机账号：云端按账号主体取对应凭据；旧任务保持空串，落到 default。
ALTER TABLE tasks ADD COLUMN zepp_account_id TEXT NOT NULL DEFAULT '';

-- 换绑账号等同计划变更：旧账号的排队作业不能继续执行。
DROP TRIGGER tasks_schedule_changed;
CREATE TRIGGER tasks_schedule_changed
AFTER UPDATE OF schedule_json, enabled, executor, tenant_id, device_id, local_id,
                timezone, kind, connection_local_id, cloud_capable, zepp_account_id ON tasks
WHEN OLD.schedule_json IS NOT NEW.schedule_json OR OLD.enabled IS NOT NEW.enabled
  OR OLD.executor IS NOT NEW.executor OR OLD.tenant_id IS NOT NEW.tenant_id
  OR OLD.device_id IS NOT NEW.device_id OR OLD.local_id IS NOT NEW.local_id
  OR OLD.timezone IS NOT NEW.timezone OR OLD.kind IS NOT NEW.kind
  OR OLD.connection_local_id IS NOT NEW.connection_local_id
  OR OLD.cloud_capable IS NOT NEW.cloud_capable
  OR OLD.zepp_account_id IS NOT NEW.zepp_account_id
BEGIN
    DELETE FROM cloud_jobs WHERE tenant_id = OLD.tenant_id AND device_id = OLD.device_id
      AND task_local_id = OLD.local_id AND status = 'queued' AND attempts = 0
      AND started_at IS NULL;
    UPDATE tasks SET next_run_at = 0, schedule_version = OLD.schedule_version + 1
    WHERE id = NEW.id;
END;
