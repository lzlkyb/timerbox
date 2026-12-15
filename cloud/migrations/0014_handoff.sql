-- 快照可删除本地镜像，交接版本必须保留，阻止迟到的旧快照重新上云。
CREATE TABLE device_handoffs (
    tenant_id INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    local_id TEXT NOT NULL,
    receipt TEXT NOT NULL,
    PRIMARY KEY (tenant_id, device_id, local_id)
);
