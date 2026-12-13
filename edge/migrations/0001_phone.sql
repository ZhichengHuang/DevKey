-- Enroll only after independent review. No grant is enabled by default.
CREATE TABLE phone_access (
  binding TEXT PRIMARY KEY NOT NULL CHECK(length(binding)=64),
  approver TEXT NOT NULL CHECK(length(approver)=88),
  resource TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN (0,1))
);
-- No foreign key cascade: removing a phone must not rearm a proof.
CREATE TABLE phone_used (
  id TEXT PRIMARY KEY NOT NULL CHECK(length(id)=36),
  deadline INTEGER NOT NULL
);
CREATE INDEX phone_used_expiry ON phone_used(deadline);
