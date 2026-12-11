-- Recurring postings gain merchant and payment method, and always record a
-- single itemized row (name = rule name, quantity 1, unit price = amount) so
-- automatic expenses look exactly like manually entered ones.

ALTER TABLE recurring_rules ADD COLUMN merchant_name TEXT;
ALTER TABLE recurring_rules ADD COLUMN payment_method TEXT NOT NULL DEFAULT 'Other';
