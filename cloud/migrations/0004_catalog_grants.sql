-- At most one live request per explicitly enrolled client.
-- Keep the terminal row until its signed window has elapsed.
CREATE TABLE catalog_grants (
    owner TEXT NOT NULL,
    device TEXT NOT NULL,
    ticket TEXT NOT NULL CHECK (length(ticket)=43),
    resource TEXT NOT NULL CHECK (length(resource)=43),
    issued INTEGER NOT NULL,
    expires INTEGER NOT NULL CHECK (expires=issued+180),
    state TEXT NOT NULL CHECK (state IN ('pending','approved','denied','collected')),
    approval_session TEXT,
    approved_until INTEGER,
    PRIMARY KEY (owner,device),
    FOREIGN KEY (owner,device) REFERENCES devices(owner,device) ON DELETE CASCADE
);
