//! Session-scoped store of routes returned by the planning tools.
//!
//! An agent picks one route out of a search result and passes its
//! `route_id` to `validate_route` / `explain_route`, which then work on that
//! exact route instead of re-running the search (which could return a
//! different route, or the same one in a different order). The store lives
//! in one [`crate::mcp::protocol::McpServer`], i.e. one stdio connection, and
//! is bounded both by route count and by serialized size. When a bound is
//! hit the oldest routes are evicted first; looking up an evicted id is an
//! explicit "expired" error, distinct from an id this session never issued.
//!
//! Ids have the form `rt-<seq>-<hash12>`: a per-session sequence number plus
//! the first 12 hex digits of the route's content hash. The hash part makes
//! an id from another session (or a typo that happens to hit a live sequence
//! number) fail as unknown instead of silently resolving to another route.

use crate::mcp::audit_receipt::sha256_value;
use crate::search::Route;
use std::collections::VecDeque;

/// Default maximum number of routes kept per session.
pub const DEFAULT_MAX_ROUTES: usize = 256;
/// Default maximum total serialized size of kept routes, in bytes.
pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// How many evicted ids are remembered so they report "expired".
const EVICTED_MEMORY: usize = 4096;

/// One stored route and what it was found for.
#[derive(Debug, Clone)]
pub struct StoredRoute {
    pub route_id: String,
    /// `sha256:<hex>` over the route's canonical JSON. Identical in the
    /// search, validate and explain responses for the same route.
    pub route_hash: String,
    /// The SMILES the search was run for, as the caller gave it.
    pub target: String,
    /// The tool that produced the route.
    pub source_tool: &'static str,
    pub route: Route,
    bytes: usize,
}

/// Result of resolving a `route_id`.
#[derive(Debug)]
pub enum Lookup<'a> {
    Found(&'a StoredRoute),
    /// Issued in this session but evicted by the count or size bound.
    Expired,
    /// Malformed, or never issued in this session.
    Unknown,
}

#[derive(Debug)]
pub struct RouteStore {
    entries: VecDeque<(u64, StoredRoute)>,
    evicted: VecDeque<String>,
    next_seq: u64,
    bytes: usize,
    max_routes: usize,
    max_bytes: usize,
}

impl Default for RouteStore {
    fn default() -> Self {
        Self::with_limits(DEFAULT_MAX_ROUTES, DEFAULT_MAX_BYTES)
    }
}

/// `sha256:<hex>` content hash of a route (canonical JSON, sorted keys).
pub fn route_hash(route: &Route) -> String {
    sha256_value(&serde_json::to_value(route).expect("Route always serializes"))
}

impl RouteStore {
    pub fn with_limits(max_routes: usize, max_bytes: usize) -> Self {
        RouteStore {
            entries: VecDeque::new(),
            evicted: VecDeque::new(),
            next_seq: 1,
            bytes: 0,
            max_routes: max_routes.max(1),
            max_bytes,
        }
    }

    pub fn max_routes(&self) -> usize {
        self.max_routes
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Stores a route and returns its id and hash. A single route larger
    /// than the whole byte budget is not stored (`None` id), so the caller
    /// can say so instead of handing out an id that cannot resolve.
    pub fn insert(
        &mut self,
        target: &str,
        source_tool: &'static str,
        route: &Route,
    ) -> (Option<String>, String) {
        let hash = route_hash(route);
        let bytes = serde_json::to_vec(route).map_or(usize::MAX, |v| v.len()) + target.len();
        if bytes > self.max_bytes {
            return (None, hash);
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let hex = hash.trim_start_matches("sha256:");
        let route_id = format!("rt-{seq}-{}", &hex[..12]);
        self.entries.push_back((
            seq,
            StoredRoute {
                route_id: route_id.clone(),
                route_hash: hash.clone(),
                target: target.to_string(),
                source_tool,
                route: route.clone(),
                bytes,
            },
        ));
        self.bytes += bytes;
        while self.entries.len() > self.max_routes || self.bytes > self.max_bytes {
            let (_, old) = self
                .entries
                .pop_front()
                .expect("non-empty while over a bound");
            self.bytes -= old.bytes;
            self.evicted.push_back(old.route_id);
            if self.evicted.len() > EVICTED_MEMORY {
                self.evicted.pop_front();
            }
        }
        (Some(route_id), hash)
    }

    pub fn get(&self, route_id: &str) -> Lookup<'_> {
        let Some(seq) = route_id
            .strip_prefix("rt-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(seq, _)| seq.parse::<u64>().ok())
        else {
            return Lookup::Unknown;
        };
        if let Ok(index) = self.entries.binary_search_by_key(&seq, |(s, _)| *s) {
            let stored = &self.entries[index].1;
            return if stored.route_id == route_id {
                Lookup::Found(stored)
            } else {
                Lookup::Unknown
            };
        }
        if self.evicted.iter().any(|id| id == route_id) {
            Lookup::Expired
        } else {
            Lookup::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(tag: &str) -> Route {
        Route {
            steps: vec![],
            depth: 0,
            score: 0.0,
            building_blocks: vec![tag.to_string()],
            confidence: 1.0,
            convergency: 0.0,
            success_probability: 1.0,
            route_cost: 0.0,
        }
    }

    #[test]
    fn insert_then_get_round_trips_with_stable_hash() {
        let mut store = RouteStore::default();
        let (id, hash) = store.insert("CCO", "find_routes", &route("CCO"));
        let id = id.unwrap();
        assert!(id.starts_with("rt-1-"));
        assert_eq!(hash, route_hash(&route("CCO")));
        match store.get(&id) {
            Lookup::Found(stored) => {
                assert_eq!(stored.route_hash, hash);
                assert_eq!(stored.target, "CCO");
            }
            other => panic!("expected found, got {other:?}"),
        }
    }

    #[test]
    fn count_bound_evicts_oldest_and_reports_expired() {
        let mut store = RouteStore::with_limits(2, usize::MAX);
        let first = store.insert("A", "find_routes", &route("A")).0.unwrap();
        store.insert("B", "find_routes", &route("B"));
        store.insert("C", "find_routes", &route("C"));
        assert_eq!(store.len(), 2);
        assert!(matches!(store.get(&first), Lookup::Expired));
    }

    #[test]
    fn byte_bound_evicts_and_oversized_route_is_not_stored() {
        let one = serde_json::to_vec(&route("A")).unwrap().len() + 1;
        let mut store = RouteStore::with_limits(100, one);
        let first = store.insert("A", "find_routes", &route("A")).0.unwrap();
        store.insert("B", "find_routes", &route("B"));
        assert!(matches!(store.get(&first), Lookup::Expired));
        let mut tiny = RouteStore::with_limits(100, 1);
        assert!(tiny.insert("A", "find_routes", &route("A")).0.is_none());
        assert!(tiny.is_empty());
    }

    #[test]
    fn malformed_foreign_or_unissued_ids_are_unknown() {
        let mut store = RouteStore::default();
        let id = store.insert("A", "find_routes", &route("A")).0.unwrap();
        assert!(matches!(store.get("nonsense"), Lookup::Unknown));
        assert!(matches!(store.get("rt-99-000000000000"), Lookup::Unknown));
        // Right sequence number, wrong hash part: another session's id.
        let forged = format!("{}x", &id[..id.len() - 1]);
        assert!(matches!(store.get(&forged), Lookup::Unknown));
    }
}
