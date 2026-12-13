-- Dedicated database, a single immutable history per deployment.
CREATE TABLE pool_history (
  stamp INTEGER PRIMARY KEY CHECK (stamp BETWEEN 1 AND 9007199254740991),
  scope TEXT NOT NULL CHECK (length(scope)=64 AND scope NOT GLOB '*[^0-9a-f]*'),
  digest TEXT NOT NULL UNIQUE CHECK (digest='' OR (length(digest)=64 AND digest NOT GLOB '*[^0-9a-f]*')),
  prior TEXT NOT NULL UNIQUE CHECK (prior='initial' OR (length(prior)=64 AND prior NOT GLOB '*[^0-9a-f]*')),
  payload TEXT NOT NULL CHECK ((digest='' AND payload='') OR
    (digest<>'' AND length(payload) BETWEEN 1 AND 65536 AND payload NOT GLOB '*[^A-Za-z0-9_-]*'))
) STRICT;

-- statement
CREATE TRIGGER pool_append BEFORE INSERT ON pool_history BEGIN
  SELECT RAISE(ABORT,'invalid pool transition')
  WHERE NEW.stamp < 1 OR NEW.stamp > (unixepoch()+1)*1000
    OR NEW.stamp <= COALESCE((SELECT MAX(stamp) FROM pool_history),0)
    OR NEW.prior <> COALESCE((SELECT digest FROM pool_history ORDER BY stamp DESC LIMIT 1),'initial')
    OR NEW.scope <> COALESCE((SELECT scope FROM pool_history ORDER BY stamp DESC LIMIT 1),NEW.scope)
    OR (NEW.digest='' AND NEW.prior='initial')
    OR (NEW.digest<>'' AND NEW.stamp <= (unixepoch()-86400)*1000)
    OR EXISTS (SELECT 1 FROM pool_history WHERE digest=NEW.digest OR prior=NEW.prior);
END;

-- statement
CREATE TRIGGER pool_immutable BEFORE UPDATE ON pool_history BEGIN
  SELECT RAISE(ABORT,'immutable pool history');
END;

-- statement
CREATE TRIGGER pool_no_delete BEFORE DELETE ON pool_history BEGIN
  SELECT RAISE(ABORT,'immutable pool history');
END;
