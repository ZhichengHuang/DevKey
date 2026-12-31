-- Optional. Run only after catalog_grants exists and users have been informed.
-- Keep the owner's initial decision, never the prompt, credentials or full identifiers.
CREATE TABLE decision_catalog (
  owner TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  recorded INTEGER NOT NULL,
  ticket_prefix TEXT NOT NULL CHECK(length(ticket_prefix)=12),
  device_prefix TEXT NOT NULL CHECK(length(device_prefix)=12),
  decision TEXT NOT NULL CHECK(decision IN ('approved','denied')),
  PRIMARY KEY(owner,seq)
);
CREATE INDEX decision_catalog_age ON decision_catalog(recorded);
CREATE TRIGGER record_decision_catalog AFTER UPDATE OF state ON catalog_grants
WHEN OLD.state='pending' AND NEW.state IN ('approved','denied')
  AND OLD.ticket=NEW.ticket AND OLD.owner=NEW.owner AND OLD.device=NEW.device
  AND EXISTS(SELECT 1 FROM sessions WHERE owner=NEW.owner AND session_hash=NEW.approval_session
    AND revoked=0 AND issued<=unixepoch() AND expires>unixepoch())
BEGIN
  INSERT INTO decision_catalog(owner,seq,recorded,ticket_prefix,device_prefix,decision)
    VALUES(NEW.owner,(SELECT coalesce(max(seq),0)+1 FROM decision_catalog WHERE owner=NEW.owner),
      unixepoch(),substr(NEW.ticket,1,12),substr(NEW.device,1,12),NEW.state);
  DELETE FROM decision_catalog WHERE owner=NEW.owner AND
    (seq <= (SELECT max(seq)-48 FROM decision_catalog WHERE owner=NEW.owner)
      OR recorded<=unixepoch()-604800);
END;
CREATE TRIGGER clear_decision_catalog AFTER UPDATE OF disabled ON accounts
WHEN NEW.disabled=1
BEGIN
  DELETE FROM decision_catalog WHERE owner=NEW.id;
END;
