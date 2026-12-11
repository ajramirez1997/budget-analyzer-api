-- Track OCR retry attempts so transient failures can be retried with
-- backoff before reaching a terminal failed state.
ALTER TABLE receipts
    ADD COLUMN ocr_attempts INTEGER NOT NULL DEFAULT 0;

ALTER TABLE receipts
    ADD COLUMN ocr_last_attempt_at TIMESTAMPTZ;

CREATE INDEX receipts_ocr_retry_idx ON receipts (ocr_last_attempt_at, status);
