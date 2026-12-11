# MCP server

`renkin-mcp` is a local JSON-RPC server over standard input/output. It lets an
agent plan, inspect, and audit with the same bounded Rust core as the CLI. It
does not fetch remote routes, upload private inputs, or make model calls.

## Install and start it

Build it from a tagged release so the server matches a published version:

```bash
cargo install renkin --locked --bin renkin-mcp      # from crates.io
renkin-mcp --version                                # prints version + protocols
```

Release pages also carry prebuilt `renkin-mcp` archives with SHA-256 sums for
Linux, macOS, and Windows (see [Install](#prebuilt-binaries) below), so hosts
that bundle RENKIN do not need a Rust toolchain. From a checkout:

```bash
cargo run --release --bin renkin-mcp
```

Register it with a stdio MCP client, for example Claude Desktop:

```json
{
  "mcpServers": {
    "renkin": { "command": "/absolute/path/to/renkin-mcp" }
  }
}
```

`renkin-mcp --version` and `--help` exit immediately without reading stdin,
so a host can use them as an install health check. Any other argument is a
usage error (exit code 2).

### Prebuilt binaries

Each GitHub release attaches `renkin-<version>-<target>.tar.gz` (`.zip` on
Windows) containing `renkin` and `renkin-mcp`, plus a `.sha256` file per
archive. Verify the checksum before installing. `cargo binstall renkin`
uses the same archives.

## Protocol support

| Revision | Negotiation | Notes |
| --- | --- | --- |
| `2024-11-05`, `2025-03-26`, `2025-06-18`, `2025-11-25` | `initialize` handshake | The requested revision is echoed when supported; an unknown one is answered with the latest listed here, per the handshake rules. |
| `2026-07-28` | per-request `_meta`, `server/discover` | No `initialize`; a modern connection rejects it as an unknown method. |

The first non-notification request pins the connection: `initialize` pins the
handshake era, and a `server/discover`, `tools/list`, or `tools/call` carrying
valid modern `_meta` pins the modern era. `ping` is answered with an empty
result in every state and never pins the connection. Tool schemas and
effective limits are advertised by `tools/list` rather than being inferred
from this page.

### Handshake clients (2024-11-05 to 2025-11-25)

Send `initialize`, then the `notifications/initialized` notification, then
use the tools. One JSON object per line on stdin:

<!-- mcp-session: handshake -->
```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"example","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"find_routes","arguments":{"smiles":"CC(=O)Oc1ccccc1C(=O)O","depth":2}}}
```

### Modern clients (2026-07-28)

There is no `initialize`. Every request carries `_meta` with the protocol
version and client capabilities; `server/discover` returns the supported
versions and capabilities:

<!-- mcp-session: modern -->
```jsonl
{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"find_routes","arguments":{"smiles":"CC(=O)Oc1ccccc1C(=O)O","depth":2},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
```

Run either block as-is with
`renkin-mcp < session.jsonl`; each request line gets exactly one response
line. `tests/mcp_cli.rs` executes both blocks from this page against the
built binary, so they stay runnable.

## Tools

| Tool | Purpose |
| --- | --- |
| `find_routes` | Search bounded retrosynthetic routes from a target SMILES. |
| `validate_route` | Audit route structure, stock coverage, and forward basis. |
| `explain_route` | Render an existing route and its findings for review. |
| `find_pareto_routes` | Return routes across explicit cost/quality trade-offs. |
| `plan_with_constraints` | Plan with explicit stock, cost, element, and family constraints. |
| `estimate_diversity` | Summarize route-set diversity without claiming experimental independence. |
| `diagnose_failure` | Report search loss signals for an unsolved target. |

`tools/list` is authoritative for each argument schema, required fields, and
stable/experimental status. Clients must reject unknown parameters rather than
assuming they are ignored.

## Search budgets

`find_routes`, `find_pareto_routes` and `plan_with_constraints` accept the same
budgets the native CLI carries, so an agent can bound a search by something
other than depth:

| Argument | Meaning |
| --- | --- |
| `beam_width` | Beam width; `0` (default) is the unlimited A* frontier. |
| `max_expansions` | Deterministic expansion budget (Syntheseus/AiZynthFinder iteration limit); reproducible across machines, unlike a timeout. |
| `max_tree_size` | Stop once this many search nodes exist (SynPlanner `max_tree_size`); a deterministic memory bound. |
| `max_branching` | Keep at most this many distinct precursor sets per expanded molecule, cheapest first (ASKCOS `max_branching` / AiZynthFinder `cutoff_number`). |
| `exclude_target_from_stock` | Never treat the target itself as stock, so an in-stock target still gets synthesis routes. |
| `timeout_secs` | Cooperative wall-clock budget, 1..3600 s; routes found before the deadline are returned. |

Absent means unlimited; a zero is refused rather than read as "stop before
doing anything". When a budget ends the search, the response opens with
`Search stopped by budget: <names>`, so a truncated answer is never
indistinguishable from a complete one. The deterministic budgets and
`exclude_target_from_stock` are standard-search arguments: with
`search_mode: coverage` they are refused rather than silently ignored.

`plan_with_constraints` enforces its route constraints *inside* the search, so
a route rejected by a constraint does not consume one of the `max_routes`
slots. When nothing eligible is found, the response says how many complete
routes the constraints rejected, which separates "no eligible route within
this budget" from "no route exists".

## Limits and receipts

Every MCP surface exposes a machine-readable capability/limit contract. It
includes accepted tool names, search and audit limits, the local-only network
stance, and cancellation behavior. Validate it at session setup and pin it in
an agent run record.

Successful modern `tools/call` responses include a redacted audit receipt when
applicable. A receipt records the tool, normalized argument hash, outcome,
and parent linkage without embedding private request bodies. It is evidence of
this local invocation, not proof of experimental synthesis success.

## Failure behavior

The server validates JSON-RPC before tool dispatch:

- malformed JSON is a `-32700` parse error;
- malformed envelopes, and a tool call sent before the era is known, are
  `-32600` invalid requests;
- a modern request for an unsupported protocol version is `-32022`, with the
  supported versions in `error.data`;
- unknown methods are `-32601`; an unknown tool name, a missing or malformed
  `_meta`, or a non-object `arguments` is `-32602`;
- arguments that do not match the tool's `inputSchema` are a tool result with
  `isError: true` and an `invalid arguments: ...` message, as the released
  2026-07-28 schema requires, so the model can correct the call;
- a request whose handler panics gets a `-32603` internal error with its id,
  and the server keeps serving the session;
- notifications produce no response;
- an invalid request never poisons the following frame.

Tool errors are structured results. Resource exhaustion, parse rejection,
deadline expiry, and route-validation failure remain distinct; none is an
empty successful route list. MCP uses stdio only, so reserve stdout for
protocol frames and send human diagnostics to stderr.

## Safe agent workflow

1. Discover tools and capability limits.
2. Submit bounded local work with explicit stock and policy where relevant.
3. Keep the route result, manifest, and receipt together.
4. Treat `partial` and `not_evaluable` as missing evidence, not success.

For audit policy and manifest fields, read the [audit reproducibility
contract](audit-reproducibility-contract.md). For browser limits, read the
[WASM API](../api/wasm.md).
