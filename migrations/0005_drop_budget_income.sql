-- The monthly income field drove no calculation (utilization and remaining both
-- derive from the spending limit), and "monthly" no longer fits named budgets.
-- The dashboard's fourth card becomes the average expense, computed from
-- recorded transactions instead.

ALTER TABLE budgets DROP COLUMN monthly_income;
