-- Dedicated private gateway DB. Retain spent ticket IDs through expiry.
CREATE TABLE review_spent (
  ticket TEXT PRIMARY KEY NOT NULL CHECK(length(ticket)=43),
  expires INTEGER NOT NULL
);
CREATE INDEX review_spent_expiry ON review_spent(expires,ticket);
