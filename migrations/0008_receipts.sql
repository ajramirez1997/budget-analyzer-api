-- Receipt images and OCR/AI extraction pipeline
-- Users can upload receipt images/PDFs, which are processed through OCR + AI
-- to extract structured expense data, then reviewed/confirmed before becoming transactions.

CREATE TABLE receipts (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    storage_key TEXT NOT NULL,              -- S3/R2/local key to the original file
    original_filename TEXT NOT NULL,         -- Original filename for reference
    mime_type TEXT NOT NULL,                 -- image/jpeg, image/png, application/pdf
    file_size_bytes BIGINT NOT NULL,         -- File size for limits/quotas
    
    -- OCR + AI extraction results (stored as JSON for flexibility)
    ocr_raw_text TEXT,                       -- Raw text from OCR
    extracted_data JSONB,                    -- Structured extraction: merchant, date, amount, items[]
    
    -- Processing status
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'processing', 'extracted', 'reviewed', 'confirmed', 'discarded', 'failed')),
    error_message TEXT,                      -- If status = 'failed', reason why
    
    -- Timestamps
    uploaded_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    processed_at TIMESTAMPTZ,                -- When OCR+AI finished
    reviewed_at TIMESTAMPTZ,                 -- When user confirmed/discarded
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX receipts_user_id_idx ON receipts (user_id);
CREATE INDEX receipts_status_idx ON receipts (user_id, status);

-- Extracted items from receipts (normalized for querying)
CREATE TABLE receipt_items (
    id UUID PRIMARY KEY,
    receipt_id UUID NOT NULL REFERENCES receipts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,                      -- Item name from receipt
    quantity NUMERIC(12, 3) NOT NULL CHECK (quantity > 0),  -- e.g., 1.5 kg, 2 units
    unit_price NUMERIC(15, 2) NOT NULL CHECK (unit_price >= 0),
    line_total NUMERIC(15, 2) NOT NULL CHECK (line_total >= 0), -- quantity * unit_price
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX receipt_items_receipt_id_idx ON receipt_items (receipt_id);

-- Receipt-transaction linkage: a confirmed receipt becomes a transaction
-- We track this relationship for auditability
CREATE TABLE receipt_transactions (
    id UUID PRIMARY KEY,
    receipt_id UUID NOT NULL REFERENCES receipts(id) ON DELETE CASCADE,
    transaction_id UUID NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT receipt_transactions_unique UNIQUE (receipt_id, transaction_id)
);

CREATE INDEX receipt_transactions_receipt_id_idx ON receipt_transactions (receipt_id);
CREATE INDEX receipt_transactions_transaction_id_idx ON receipt_transactions (transaction_id);