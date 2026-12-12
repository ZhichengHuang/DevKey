-- Session secrets stay on the client. Keep revoked hashes until after the
-- signed login proof expires, so repeating a proof cannot reopen a session.
CREATE TABLE sessions (
    session_hash TEXT PRIMARY KEY NOT NULL CHECK (length(session_hash) = 43),
    owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    issued INTEGER NOT NULL,
    expires INTEGER NOT NULL CHECK (expires > issued AND expires <= issued + 900),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0,1))
);
CREATE INDEX sessions_owner ON sessions(owner, revoked, expires);
CREATE INDEX sessions_expiry ON sessions(expires);

CREATE TRIGGER disable_sessions AFTER UPDATE OF disabled ON accounts
WHEN NEW.disabled = 1
BEGIN
    UPDATE sessions SET revoked=1 WHERE owner=NEW.id AND revoked=0;
END;

CREATE TRIGGER prune_expired_sessions AFTER INSERT ON sessions
BEGIN
    DELETE FROM sessions WHERE session_hash IN (
        SELECT session_hash FROM sessions WHERE expires <= NEW.issued
        ORDER BY expires LIMIT 100
    );
END;
