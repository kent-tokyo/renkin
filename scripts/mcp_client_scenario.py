#!/usr/bin/env python3
"""Release scenario for renkin-mcp, driven by the official MCP Python SDK.

Constrained search -> pick the 2nd route -> validate it -> explain it, all by
route_id in one stdio session. Fails (exit 1) unless the validated and
explained route have the same route_hash and step sequence as the chosen one.

Usage: python scripts/mcp_client_scenario.py path/to/renkin-mcp
Requires: pip install mcp
"""
import asyncio
import sys

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

TARGET = "CC(=O)Oc1ccccc1C(=O)O"


def attr(obj, snake, camel):
    """SDK 1.x uses camelCase fields, SDK 2.x snake_case."""
    return getattr(obj, snake) if hasattr(obj, snake) else getattr(obj, camel)


def ok(result):
    assert not attr(result, "is_error", "isError"), result
    return attr(result, "structured_content", "structuredContent")


def steps(route):
    return [(s["target"], s["precursors"]) for s in route["steps"]]


async def main(binary: str) -> None:
    params = StdioServerParameters(command=binary, args=[])
    async with stdio_client(params) as (read, write):
        async with ClientSession(read, write) as session:
            init = await session.initialize()
            version = attr(init, "protocol_version", "protocolVersion")
            print(f"negotiated protocol: {version}")
            tools = await session.list_tools()
            names = {t.name for t in tools.tools}
            assert {"plan_with_constraints", "validate_route", "explain_route"} <= names, names

            search = await session.call_tool(
                "plan_with_constraints", {"smiles": TARGET, "max_steps": 2, "max_routes": 5}
            )
            routes = ok(search)["routes"]
            assert len(routes) >= 2, routes
            chosen = routes[1]
            route_id = chosen["route_id"]
            print(f"chose route 2: {route_id} {chosen['route_hash']}")

            validated = await session.call_tool("validate_route", {"route_id": route_id})
            v = ok(validated)
            assert v["route"]["route_hash"] == chosen["route_hash"], v
            assert steps(v["route"]) == steps(chosen), v
            print(f"validate: verdict={v['verdict']} checks={v['checks_performed']}")

            explained = await session.call_tool("explain_route", {"route_id": route_id})
            e = ok(explained)["routes"][0]
            assert e["route_hash"] == chosen["route_hash"], e
            assert steps(e) == steps(chosen), e
            print("explain: same route_hash and steps")
    print("OK: search -> 2nd route -> validate -> explain")


if __name__ == "__main__":
    asyncio.run(main(sys.argv[1]))
