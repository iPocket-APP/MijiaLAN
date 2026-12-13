ALTER TABLE diagnostic_reports ADD COLUMN feedback_category TEXT NOT NULL DEFAULT '';
ALTER TABLE diagnostic_reports ADD COLUMN feedback_message TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_reports_feedback ON diagnostic_reports(feedback_category, created_at DESC);
