-- Stores the uploader's own choices (budget, expense description, notes) on
-- the receipt row, so the review form always starts from them and OCR/AI
-- values can never overwrite user input.

ALTER TABLE receipts
    ADD COLUMN budget_id UUID REFERENCES budgets (id) ON DELETE SET NULL;

ALTER TABLE receipts
    ADD COLUMN user_description TEXT;

ALTER TABLE receipts
    ADD COLUMN user_notes TEXT;

CREATE INDEX receipts_budget_idx ON receipts (budget_id);
