-- Budgets become named, reusable containers instead of one-per-month periods.
-- Existing budgets keep their identity: the period becomes the budget's name,
-- and the one-budget-per-month rule is dropped so any number of budgets can
-- coexist. Notes are replaced by the name, per the product decision.

ALTER TABLE budgets ADD COLUMN name TEXT NOT NULL DEFAULT '';

UPDATE budgets SET name = to_char(period_start, 'YYYY-MM');

ALTER TABLE budgets DROP CONSTRAINT budgets_user_period_unique;
DROP INDEX budgets_user_period_idx;

ALTER TABLE budgets DROP COLUMN period_start;
ALTER TABLE budgets DROP COLUMN notes;

ALTER TABLE budgets ADD CONSTRAINT budgets_user_name_unique UNIQUE (user_id, name);
CREATE INDEX budgets_user_created_idx ON budgets (user_id, created_at DESC);
