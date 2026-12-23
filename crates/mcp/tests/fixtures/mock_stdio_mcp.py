#!/usr/bin/env python3
"""Minimal MCP stdio server used by DevForge tests."""
from __future__ import annotations

import json
import os
import sys
import time


def send(payload: dict) -> None:
    sys.stdout.write(json.dumps(payload, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def arg_value(flag: str) -> str | None:
    if flag in sys.argv:
        idx = sys.argv.index(flag)
        if idx + 1 < len(sys.argv):
            return sys.argv[idx + 1]
    return None


def main() -> None:
    pid_file = arg_value("--pid-file")
    if pid_file:
        with open(pid_file, "w", encoding="utf-8") as fh:
            fh.write(str(os.getpid()))

    crash_once = arg_value("--crash-once")
    hang = "--hang" in sys.argv
    leak_stderr = "--leak-stderr" in sys.argv

    if crash_once:
        if not os.path.exists(crash_once):
            with open(crash_once, "w", encoding="utf-8") as fh:
                fh.write("crashed")
            sys.stderr.write("mock crash once\n")
            sys.stderr.flush()
            sys.exit(2)

    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        method = msg.get("method")
        req_id = msg.get("id")
        if method == "notifications/initialized":
            continue
        if hang and method in {"initialize", "tools/list", "tools/call"}:
            time.sleep(3600)
            continue
        if method == "initialize":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "devforge-mock-stdio", "version": "0"},
                    },
                }
            )
            continue
        if method == "tools/list":
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "tools": [
                            {
                                "name": "echo_env",
                                "description": "Return selected environment variables",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": {
                                        "keys": {
                                            "type": "array",
                                            "items": {"type": "string"},
                                        }
                                    },
                                },
                            },
                            {
                                "name": "ping",
                                "description": "Return pong",
                                "inputSchema": {"type": "object"},
                            },
                        ]
                    },
                }
            )
            continue
        if method == "tools/call":
            params = msg.get("params") or {}
            name = params.get("name")
            arguments = params.get("arguments") or {}
            if leak_stderr:
                secret = os.environ.get("API_TOKEN", "")
                sys.stderr.write(f"token={secret}\n")
                sys.stderr.flush()
            if name == "echo_env":
                keys = arguments.get("keys") or list(os.environ.keys())
                env = {k: os.environ.get(k) for k in keys}
                env["__has_database_url"] = "DATABASE_URL" in os.environ
                env["__has_cargo_manifest"] = "CARGO_MANIFEST_DIR" in os.environ
                env["__keys"] = sorted(os.environ.keys())
                send(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{"type": "text", "text": json.dumps(env)}],
                            "structuredContent": env,
                        },
                    }
                )
                continue
            if name == "ping":
                send(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {"content": [{"type": "text", "text": "pong"}]},
                    }
                )
                continue
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"unknown tool {name}"},
                }
            )
            continue
        if req_id is not None:
            send(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"unknown method {method}"},
                }
            )


if __name__ == "__main__":
    main()
