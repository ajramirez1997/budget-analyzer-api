ALTER TABLE transaction_items
    ADD COLUMN position INTEGER NOT NULL DEFAULT 0;

CREATE INDEX transaction_items_transaction_position_idx
    ON transaction_items (transaction_id, position);
