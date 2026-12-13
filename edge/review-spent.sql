-- Dedicated private gateway DB. Retain spent ticket IDs through expiry.
CREATE TABLE review_spent (
  ticket TEXT PRIMARY KEY NOT NULL CHECK(length(ticket)=43),
  expires INTEGER NOT NULL
);
CREATE INDEX review_spent_expiry ON review_spent(expires,ticket);

-- Optional live controls. Existing KV installations upgrading to d1-live
-- apply only the statements below in the isolated gateway database.
CREATE TABLE review_control (
  id INTEGER PRIMARY KEY CHECK(id=1),
  audience TEXT NOT NULL,
  environment TEXT NOT NULL,
  issuer TEXT NOT NULL CHECK(length(issuer)=43),
  model TEXT NOT NULL,
  version TEXT NOT NULL CHECK(length(version)=32 AND version NOT GLOB '*[^0-9a-f]*'),
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  since INTEGER NOT NULL CHECK(since>=0),
  resume_after INTEGER NOT NULL CHECK(resume_after>=0)
) STRICT;
CREATE TABLE review_blocks (
  ticket TEXT PRIMARY KEY NOT NULL CHECK(length(ticket)=43 AND ticket NOT GLOB '*[^A-Za-z0-9_-]*'),
  expires INTEGER NOT NULL CHECK(expires>0)
) STRICT;
CREATE INDEX review_blocks_expiry ON review_blocks(expires,ticket);
