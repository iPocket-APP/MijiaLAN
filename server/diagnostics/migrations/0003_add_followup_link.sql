-- Optional one-way follow-up linkage for post-update report comparisons (zero tokens, zero server-side reply state).
ALTER TABLE diagnostic_reports ADD COLUMN parent_code TEXT NOT NULL DEFAULT '';
ALTER TABLE diagnostic_reports ADD COLUMN follow_up_outcome TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_reports_parent_code
    ON diagnostic_reports (parent_code, created_at ASC);
