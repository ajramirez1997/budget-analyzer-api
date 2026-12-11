-- Recurring expense automation and soft-delete for budgets.
-- Recurring rules post an expense transaction automatically on their
-- schedule; reminders are deduplicated per rule + occurrence + kind.

CREATE TABLE recurring_rules (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    amount NUMERIC(15, 2) NOT NULL CHECK (amount > 0),
    budget_id UUID NOT NULL REFERENCES budgets(id) ON DELETE CASCADE,
    budget_category_id UUID NOT NULL REFERENCES budget_categories(id) ON DELETE RESTRICT,
    cadence TEXT NOT NULL CHECK (cadence IN ('weekly', 'monthly', 'yearly')),
    weekday SMALLINT CHECK (weekday BETWEEN 0 AND 6),
    day_of_month SMALLINT CHECK (day_of_month BETWEEN 1 AND 31),
    yearly_month SMALLINT CHECK (yearly_month BETWEEN 1 AND 12),
    yearly_day SMALLINT CHECK (yearly_day BETWEEN 1 AND 31),
    start_date DATE NOT NULL,
    next_run_at DATE NOT NULL,
    last_posted_date DATE,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    needs_attention BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT recurring_rules_cadence_params CHECK (
        (cadence = 'weekly' AND weekday IS NOT NULL AND day_of_month IS NULL
           AND yearly_month IS NULL AND yearly_day IS NULL)
        OR (cadence = 'monthly' AND weekday IS NULL AND day_of_month IS NOT NULL
           AND yearly_month IS NULL AND yearly_day IS NULL)
        OR (cadence = 'yearly' AND weekday IS NULL AND day_of_month IS NULL
           AND yearly_month IS NOT NULL AND yearly_day IS NOT NULL)
    )
);

CREATE INDEX recurring_rules_due_idx ON recurring_rules (next_run_at) WHERE is_active;
CREATE INDEX recurring_rules_user_idx ON recurring_rules (user_id, is_active);

CREATE TABLE recurring_reminders (
    id UUID PRIMARY KEY,
    rule_id UUID NOT NULL REFERENCES recurring_rules(id) ON DELETE CASCADE,
    occurrence_date DATE NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('upcoming', 'due', 'posted')),
    sent_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT recurring_reminders_unique UNIQUE (rule_id, occurrence_date, kind)
);

ALTER TABLE budgets ADD COLUMN archived_at TIMESTAMPTZ;
