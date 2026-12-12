-- 任务镜像改为「按设备」存：两台电脑各自推快照时不会互相删掉对方的任务，
-- 也不需要选主或做冲突合并。同时补上「云端可执行」标记与命令队列。

CREATE TABLE tasks_v2 (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id           INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id           INTEGER REFERENCES devices(id) ON DELETE CASCADE,
    local_id            TEXT    NOT NULL,
    kind                TEXT    NOT NULL,
    name                TEXT    NOT NULL,
    schedule_json       TEXT    NOT NULL,
    executor            TEXT    NOT NULL DEFAULT 'local',
    enabled             INTEGER NOT NULL DEFAULT 1,
    template_id         TEXT,
    connection_local_id TEXT,
    cloud_capable       INTEGER NOT NULL DEFAULT 0,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    UNIQUE (tenant_id, device_id, local_id)
);

INSERT INTO tasks_v2 (
    id, tenant_id, device_id, local_id, kind, name, schedule_json, executor, enabled,
    template_id, connection_local_id, cloud_capable, created_at, updated_at
)
SELECT id, tenant_id, NULL, local_id, kind, name, schedule_json, executor, enabled,
       template_id, connection_local_id, 0, created_at, updated_at
FROM tasks;

DROP TABLE tasks;
ALTER TABLE tasks_v2 RENAME TO tasks;
CREATE INDEX tasks_device ON tasks(tenant_id, device_id);

-- 网页「立即执行」排队给桌面端：桌面端心跳取走，执行完回执。
CREATE TABLE commands (
    id            TEXT    PRIMARY KEY,
    tenant_id     INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id     INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    task_local_id TEXT    NOT NULL,
    created_at    INTEGER NOT NULL,
    delivered_at  INTEGER,
    done_at       INTEGER,
    status        TEXT    NOT NULL DEFAULT 'pending', -- pending|delivered|done|failed|expired
    detail        TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX commands_open ON commands(tenant_id, device_id, status, created_at);