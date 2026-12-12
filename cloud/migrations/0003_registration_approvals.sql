-- An operator approves a site-specific account ID, never a bearer code.
-- Existing users still authenticate against accounts. Keep the table private.
CREATE TABLE registration_approvals (
    account_id TEXT NOT NULL PRIMARY KEY
        CHECK(length(account_id)=43 AND account_id NOT GLOB '*[^A-Za-z0-9_-]*'),
    approved_at INTEGER NOT NULL DEFAULT (unixepoch()),
    expires INTEGER NOT NULL,
    CHECK(typeof(approved_at)='integer' AND typeof(expires)='integer'
        AND expires>approved_at AND expires-approved_at<=86400)
);

-- Enrollment and consumption share the same database statement. No change
-- to the approved key can re-enable a disabled account.
CREATE TRIGGER consume_registration_approval AFTER INSERT ON accounts
BEGIN
    DELETE FROM registration_approvals WHERE account_id=NEW.id;
END;
