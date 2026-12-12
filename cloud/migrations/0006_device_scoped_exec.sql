-- 云端执行按设备隔离。
--
-- 任务镜像从 0002 起就是按设备存的，但执行侧一直是租户级：
-- - `cloud_jobs` 的唯一键只有 (tenant, task_local_id, day)。一个账号配了两台电脑时，
--   两边都有 `zepp-step` 这类默认任务，当天只会建出一个作业，另一台永远不跑；
-- - `runs` 不记设备，桌面端拉执行记录时会把另一台电脑的结果记进自己的日志；
-- - `credentials` 的唯一键是 (tenant, kind, subject)，而 Zepp 的主体固定是 `default`，
--   两台电脑的账号密码会互相覆盖 —— 用着别人的账号登录。

ALTER TABLE cloud_jobs ADD COLUMN device_id INTEGER REFERENCES devices(id) ON DELETE CASCADE;
-- 旧作业尽力归到当初那条任务所在的设备；找不到就留空，跑完即止
UPDATE cloud_jobs SET device_id = (
    SELECT MIN(t.device_id) FROM tasks t
    WHERE t.tenant_id = cloud_jobs.tenant_id AND t.local_id = cloud_jobs.task_local_id
);
DROP INDEX cloud_jobs_day;
CREATE UNIQUE INDEX cloud_jobs_day
    ON cloud_jobs(tenant_id, device_id, task_local_id, business_day);

ALTER TABLE runs ADD COLUMN device_id INTEGER REFERENCES devices(id) ON DELETE CASCADE;
UPDATE runs SET device_id = (
    SELECT MIN(t.device_id) FROM tasks t
    WHERE t.tenant_id = runs.tenant_id AND t.local_id = runs.task_local_id
);
CREATE INDEX runs_device_time ON runs(tenant_id, device_id, created_at);

-- 凭据改成「属于某台设备」。旧行没法判断是哪台电脑传的，留空：查询按设备走，
-- 它们不再命中，桌面端下一次上传就会补上具体归属。
CREATE TABLE credentials_v2 (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id   INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id   INTEGER REFERENCES devices(id) ON DELETE CASCADE,
    kind        TEXT    NOT NULL, -- newapi-token | zepp-account
    subject     TEXT    NOT NULL, -- 站点授权引用 / 固定为 default 的 Zepp 主体
    ciphertext  BLOB    NOT NULL,
    key_version INTEGER NOT NULL DEFAULT 1,
    fingerprint TEXT    NOT NULL,
    label       TEXT    NOT NULL DEFAULT '',
    origin      TEXT    NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL,
    UNIQUE (tenant_id, device_id, kind, subject)
);

INSERT INTO credentials_v2 (
    id, tenant_id, device_id, kind, subject, ciphertext, key_version,
    fingerprint, label, origin, created_at
)
SELECT id, tenant_id, NULL, kind, subject, ciphertext, key_version,
       fingerprint, label, origin, created_at
FROM credentials;

DROP TABLE credentials;
ALTER TABLE credentials_v2 RENAME TO credentials;

-- 0002 迁移前的旧镜像没有设备归属；之后每次推快照都会按设备另建一行，
-- 这些旧行永远不会被选中（执行器只认带设备的），清掉免得一直躺着。
DELETE FROM cloud_jobs WHERE device_id IS NULL;
DELETE FROM tasks WHERE device_id IS NULL;

