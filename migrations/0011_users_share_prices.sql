-- Community price sharing is anonymous and opt-out: users contribute item
-- prices to nearby-shopper suggestions unless they disable it.
ALTER TABLE users ADD COLUMN share_prices BOOLEAN NOT NULL DEFAULT TRUE;
