//! Method and path policy for a verified ShipKey grant. Deliberately separate
//! from pathless policies so dropping the request cannot skip a restriction.
use super::{Claims, Error, Gateway, MAX_POLICY, Pool, Rule};
use serde::{Deserialize, Deserializer};

/// Construct only from the actual, canonical upstream route. Never trust
/// caller-supplied origin, query strings, rewritten paths or override headers.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub environment: &'a str,
    pub provider: &'a str,
    pub method: &'a str,
    /// Absolute provider path, without the provider prefix or any query.
    pub path: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    issuers: Vec<Rule>,
    routes: Vec<Route>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    provider: String,
    allow: Vec<Filter>,
    deny: Vec<Filter>,
}

// A missing condition is unconstrained. Reject explicit nulls rather than
// silently widening allow or turning a malformed exception into a valid rule.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    path: String,
    #[serde(default, deserialize_with = "present")]
    methods: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    origins: Option<Vec<Pool>>,
    #[serde(default, deserialize_with = "present")]
    unless: Option<String>,
}

fn identifier(value: &str) -> bool {
    (1..=41).contains(&value.len())
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn verb(method: &str) -> bool {
    matches!(
        method,
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
    )
}

fn canonical(path: &str) -> bool {
    path.len() <= 1024
        && path.starts_with('/')
        && !path.contains("//")
        && !path.split('/').any(|p| matches!(p, "." | ".."))
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~:".contains(&b))
}

impl Filter {
    fn valid(&self, routes: &[Route], issuers: &[Rule], provider: &str) -> bool {
        canonical(&self.path)
            && self
                .methods
                .as_ref()
                .is_none_or(|v| (1..=7).contains(&v.len()) && v.iter().all(|m| verb(m)))
            && self
                .origins
                .as_ref()
                .is_none_or(|v| (1..=2).contains(&v.len()))
            && self.unless.as_ref().is_none_or(|scope| {
                identifier(scope)
                    && !routes.iter().any(|r| r.provider == *scope)
                    && issuers.iter().any(|i| {
                        i.providers.contains(scope) && i.providers.iter().any(|p| p == provider)
                    })
            })
    }

    fn applies(&self, req: Request<'_>, issuer: &Rule, grant: &Claims, deny: bool) -> bool {
        if self
            .origins
            .as_ref()
            .is_some_and(|v| !v.contains(&issuer.origin))
            || self
                .methods
                .as_ref()
                .is_some_and(|v| !v.iter().any(|m| m == req.method))
            || self
                .unless
                .as_ref()
                .is_some_and(|scope| issuer.providers.contains(scope) && grant.p.contains(scope))
        {
            return false;
        }
        if deny {
            req.path
                .get(..self.path.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(&self.path))
        } else {
            req.path.starts_with(&self.path)
        }
    }
}

/// No public pathless authorization API on this type.
pub struct RequestGateway {
    verifier: Gateway,
    routes: Vec<Route>,
}

impl RequestGateway {
    pub fn from_policy(bytes: &[u8]) -> Result<Self, Error> {
        use Error::Configuration;
        if bytes.len() > MAX_POLICY {
            return Err(Configuration);
        }
        let Policy { issuers, routes } =
            serde_json::from_slice(bytes).map_err(|_| Configuration)?;
        if !(1..=32).contains(&routes.len()) || !(1..=8).contains(&issuers.len()) {
            return Err(Configuration);
        }
        for (index, route) in routes.iter().enumerate() {
            if !identifier(&route.provider)
                || routes[..index]
                    .iter()
                    .any(|other| other.provider == route.provider)
                || !issuers
                    .iter()
                    .any(|i| i.providers.contains(&route.provider))
                || !(1..=64).contains(&route.allow.len())
                || route.deny.len() > 64
                || !route
                    .allow
                    .iter()
                    .chain(&route.deny)
                    .all(|r| r.valid(&routes, &issuers, &route.provider))
            {
                return Err(Configuration);
            }
        }
        Ok(Self {
            verifier: Gateway::from_rules(issuers)?,
            routes,
        })
    }

    fn check(&self, token: &str, req: Request<'_>, now_ms: u64) -> Result<(Pool, Claims), Error> {
        if !verb(req.method) || !canonical(req.path) {
            return Err(Error::Denied);
        }
        let route = self
            .routes
            .iter()
            .find(|r| r.provider == req.provider)
            .ok_or(Error::Denied)?;
        let (rule, claims, _) =
            self.verifier
                .verified(token, req.environment, req.provider, now_ms)?;
        if route
            .deny
            .iter()
            .any(|r| r.applies(req, rule, &claims, true))
            || !route
                .allow
                .iter()
                .any(|r| r.applies(req, rule, &claims, false))
        {
            return Err(Error::Denied);
        }
        Ok((rule.origin, claims))
    }

    /// Evaluate a single request with a fresh trusted revocation snapshot.
    pub fn authorize(
        &self,
        token: &str,
        req: Request<'_>,
        store: Option<&[u8]>,
        now_ms: u64,
    ) -> Result<Pool, Error> {
        let (pool, claims) = self.check(token, req, now_ms)?;
        Gateway::check_store(&claims, store, now_ms)?;
        Ok(pool)
    }

    /// Consult the trusted live issuer only after matching all route restrictions.
    pub fn authorize_live(
        &self,
        token: &str,
        req: Request<'_>,
        now_ms: u64,
        is_active: impl FnOnce(&str) -> Option<bool>,
    ) -> Result<Pool, Error> {
        let (pool, claims) = self.check(token, req, now_ms)?;
        match is_active(&claims.gid) {
            Some(true) => Ok(pool),
            Some(false) => Err(Error::Denied),
            None => Err(Error::RevocationsUnavailable),
        }
    }
}
