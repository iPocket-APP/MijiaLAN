-- MijiaLAN manual diagnostic reports (no client IPs, tokens, or hardware DIDs).
CREATE TABLE IF NOT EXISTS diagnostic_reports (
    code TEXT PRIMARY KEY,
    day TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    app_version TEXT NOT NULL,
    build TEXT NOT NULL,
    macos TEXT NOT NULL,
    language TEXT NOT NULL,
    bridge_status TEXT NOT NULL,
    paired INTEGER NOT NULL,
    accessories INTEGER NOT NULL,
    device_count INTEGER NOT NULL,
    offline_count INTEGER NOT NULL,
    missing_spec_count INTEGER NOT NULL,
    failure_count INTEGER NOT NULL,
    models_summary TEXT NOT NULL,
    payload_json TEXT NOT NULL
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_diagnostic_reports_created_at
    ON diagnostic_reports (created_at DESC);

CREATE INDEX IF NOT EXISTS idx_diagnostic_reports_day
    ON diagnostic_reports (day);

CREATE INDEX IF NOT EXISTS idx_diagnostic_reports_expires_at
    ON diagnostic_reports (expires_at);
