-- Zepp 刷步的 app_token 缓存：成功登录后加密存一份，后续刷步直接复用，减少登录次数
-- （上游按出口 IP 累计登录次数限流，同机所有租户共用出口，每次都完整登录会很快打满额度）。
-- 密文用租户派生密钥封装，aad 绑定用途与凭据主体；设备 / 租户删除时随外键级联清除。
-- 旧镜像不认识这张表，不影响旧代码读写其它表；回滚无需处理它。
CREATE TABLE zepp_tokens (
    tenant_id   INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    device_id   INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    subject     TEXT    NOT NULL, -- 凭据主体（刷步账号标识；旧任务为 default）
    ciphertext  BLOB    NOT NULL,
    key_version INTEGER NOT NULL DEFAULT 1,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, device_id, subject)
);
