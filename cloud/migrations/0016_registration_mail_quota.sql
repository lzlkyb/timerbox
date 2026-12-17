-- Persist hourly registration-code send reservations so concurrent requests
-- and process restarts cannot reset or race past the global limit.
CREATE TABLE registration_mail_sends (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    reserved_at INTEGER NOT NULL
);

CREATE INDEX registration_mail_sends_reserved_at
    ON registration_mail_sends(reserved_at);
