-- M6/M7：全站设置、邮箱验证码、渠道密钥版本。

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- 开放注册的邮箱验证码：只存哈希，10 分钟有效，用掉即删。
CREATE TABLE email_codes (
    email      TEXT PRIMARY KEY,
    code_hash  TEXT    NOT NULL,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0
);

-- 主密钥轮换时逐行重包，所以每行要知道自己是哪个版本封的。
ALTER TABLE channels ADD COLUMN key_version INTEGER NOT NULL DEFAULT 1;
