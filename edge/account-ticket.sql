-- Supplemental index in the accounts database after migration 0004.
-- Keep it non-unique. Duplicate tickets deny access until reconciled.
CREATE INDEX devkey_live_ticket ON catalog_grants(ticket);
