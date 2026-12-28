//! Compare public routes supplied by the operator, without discovering
//! files or accounts. Only an exact resource in the reviewed set can leave
//! this module as a route for cloud-setup or cloud-profile.
use super::{Result, Route, grants, json};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) const MAX_BYTES: usize = 65536;
const INVALID: &str =
    "Expected a public inventory with 1 to 64 unique routes. Check every site and target.";
const MISMATCH: &str = "Inventory or resource differs from the selection. Review the routes again.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    routes: Vec<Route>,
}

struct Inventory {
    digest: String,
    routes: BTreeMap<String, Route>,
    counts: BTreeMap<String, usize>,
}

impl Inventory {
    fn parse(data: &[u8]) -> Result<Self> {
        if data.len() > MAX_BYTES {
            return Err(INVALID);
        }
        // Serde also accepts positional arrays for structs. Check shape
        // and still decode the original bytes to reject duplicate fields.
        let shape: Value = serde_json::from_slice(data).map_err(|_| INVALID)?;
        let rows = shape["routes"].as_array().ok_or(INVALID)?;
        if !(1..=64).contains(&rows.len()) || rows.iter().any(|r| !r["target"].is_object()) {
            return Err(INVALID);
        }
        let input: Input = serde_json::from_slice(data).map_err(|_| INVALID)?;
        let mut routes = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for route in input.routes {
            let route = route.validate().map_err(|_| INVALID)?;
            let resource = route.target.resource(&route.site);
            *counts
                .entry(route.target.environment.to_ascii_lowercase())
                .or_default() += 1;
            if routes.insert(resource, route).is_some() {
                return Err(INVALID);
            }
        }
        // Each resource already commits to the site, provider-specific
        // audience, exact environment spelling and issuer public key.
        let mut hash = Sha256::new();
        hash.update(b"devkey.cloud.routes.v1\0");
        for id in routes.keys() {
            hash.update(id.as_bytes());
            hash.update([0]);
        }
        Ok(Self {
            digest: format!("{:x}", hash.finalize()),
            routes,
            counts,
        })
    }

    fn same_name(&self, route: &Route) -> usize {
        self.counts[&route.target.environment.to_ascii_lowercase()]
    }
}

pub(super) fn report(data: &[u8]) -> Result<String> {
    let inventory = Inventory::parse(data)?;
    let entries: Vec<_> = inventory.routes.iter().map(|(resource,route)| {
        json!({"route":route,"resource":resource,"sameNameCount":inventory.same_name(route)})
    }).collect();
    Ok(json!({
        "inventorySha256":inventory.digest,
        "sameNameGroups":inventory.counts.values().filter(|&&n| n > 1).count(),
        "entries":entries, "localOnly":true,"enrollmentChecked":false
    })
    .to_string())
}

#[derive(Clone, Copy)]
pub(super) struct Selection<'a> {
    pub(super) digest: &'a str,
    resource: &'a str,
}

impl<'a> Selection<'a> {
    pub(super) fn new(digest: &'a str, resource: &'a str) -> Result<Self> {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !grants::id(resource)
        {
            return Err(MISMATCH);
        }
        Ok(Self { digest, resource })
    }

    pub(super) fn select(self, data: &[u8]) -> Result<(Route, usize)> {
        let mut inventory = Inventory::parse(data)?;
        if self.digest != inventory.digest {
            return Err(MISMATCH);
        }
        let route = inventory.routes.remove(self.resource).ok_or(MISMATCH)?;
        let count = inventory.same_name(&route);
        Ok((route, count))
    }
}
