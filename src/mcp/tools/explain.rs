//! `explain_route` and `route_id` resolution.

use super::*;

/// Resolves the `route_id` argument of `validate_route` / `explain_route`.
/// `Ok(None)` means the caller passed `smiles` instead (search mode).
pub(super) fn resolve_route_id(
    smiles: &str,
    args: &Value,
    store: &RouteStore,
) -> Result<Option<StoredRoute>, ToolOutcome> {
    let route_id = args.get("route_id").and_then(Value::as_str);
    let smiles = Some(smiles).filter(|s| !s.is_empty());
    match (route_id, smiles) {
        (Some(_), Some(_)) => Err(ToolOutcome::error(
            "pass either smiles (search, then use the top route) or route_id (a route returned earlier in this session), not both",
        )),
        (None, None) => Err(ToolOutcome::error(
            "missing required argument: smiles or route_id",
        )),
        (None, Some(_)) => Ok(None),
        (Some(id), None) => {
            for search_only in ["depth", "max_routes"] {
                if args.get(search_only).is_some() {
                    return Err(ToolOutcome::error(format!(
                        "{search_only} applies only with smiles; a route_id names an already-found route"
                    )));
                }
            }
            match store.get(id) {
                Lookup::Found(stored) => Ok(Some(stored.clone())),
                Lookup::Expired => Err(ToolOutcome::error(format!(
                    "route_id expired: {id} was evicted (this session keeps at most {} routes / {} bytes); run the search again",
                    store.max_routes(),
                    store.max_bytes()
                ))),
                Lookup::Unknown => Err(ToolOutcome::error(format!(
                    "unknown route_id: {id} (route ids are valid only in the MCP session that returned them)"
                ))),
            }
        }
    }
}

pub(super) fn handle_explain_route(
    smiles: &str,
    args: &Value,
    store: &mut RouteStore,
) -> ToolOutcome {
    let selected = match resolve_route_id(smiles, args, store) {
        Ok(selected) => selected,
        Err(error) => return error,
    };
    if let Some(stored) = selected {
        let text = explain_route(&stored.route, &stored.target, 1);
        let mut route = structured_stored_route(1, &stored);
        route["explanation"] = json!(text);
        return ToolOutcome::ok_structured(
            format!(
                "route_id: {}\nroute_hash: {}\n\n{text}",
                stored.route_id, stored.route_hash
            ),
            json!({"target": stored.target, "source": "route_id", "routes": [route]}),
        );
    }
    let depth = match bounded_u32_arg(args, "depth", 5) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let max_routes = match bounded_usize_arg(args, "max_routes", 1) {
        Ok(value) => value,
        Err(error) => return ToolOutcome::error(error),
    };
    let engine = search_engine();
    let config = SearchConfig {
        max_depth: depth,
        max_routes,
        ..Default::default()
    };
    note_search();
    let (routes, _) = match engine.find_routes(smiles, &config) {
        Ok(r) => r,
        Err(e) => return ToolOutcome::error(format!("search error: {e}")),
    };
    if routes.is_empty() {
        return ToolOutcome::ok_structured(
            format!("No routes found for {smiles}."),
            json!({"target": smiles, "source": "search", "routes": []}),
        );
    }
    let (mut structured_routes, id_lines) = store_routes(
        store,
        smiles,
        "explain_route",
        routes.iter().enumerate().map(|(i, r)| (i + 1, r)),
    );
    let mut text = String::new();
    for (i, r) in routes.iter().enumerate() {
        let explanation = explain_route(r, smiles, i + 1);
        structured_routes[i]["explanation"] = json!(explanation);
        text.push_str(&id_lines[i]);
        text.push_str(&explanation);
    }
    ToolOutcome::ok_structured(
        text,
        json!({"target": smiles, "source": "search", "routes": structured_routes}),
    )
}
