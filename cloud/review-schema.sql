-- Optional, separate from the ordinary accounts migration set.
CREATE TABLE review_access (
 owner TEXT NOT NULL, device TEXT NOT NULL, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
 PRIMARY KEY(owner,device),
 FOREIGN KEY(owner,device) REFERENCES devices(owner,device) ON DELETE CASCADE
);
-- Keep the row after redemption to prevent resubmission. The ciphertext for
-- review is cleared on decision. Purge expired rows even if never reviewed.
CREATE TABLE review_requests (
 owner TEXT NOT NULL, device TEXT NOT NULL, ticket TEXT NOT NULL UNIQUE CHECK(length(ticket)=43),
 resource TEXT NOT NULL CHECK(length(resource)=43), issued INTEGER NOT NULL,
 expires INTEGER NOT NULL CHECK(expires=issued+180),
 state TEXT NOT NULL CHECK(state IN ('pending','approved','denied','spent')),
 details TEXT, approval_session TEXT, approved_until INTEGER,
 PRIMARY KEY(owner,device),
 FOREIGN KEY(owner,device) REFERENCES review_access(owner,device) ON DELETE CASCADE
);
CREATE INDEX review_requests_expiry ON review_requests(expires,ticket);
