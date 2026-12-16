#!/usr/bin/python3
import json
import os
import sys


def action(thing, act, summary, properties, required, *, mutates=False, needs_root=False):
    return {
        "thing": thing, "act": act, "summary": summary,
        "description": "A long description of this fixture action from the command.",
        "mutates": mutates, "needs_root": needs_root,
        "input_schema": {
            "type": "object", "properties": properties, "required": required,
            "additionalProperties": False,
        },
        "output_schema": {
            "type": "object", "properties": {"action": {"type": "string"}, "thread": {"type": "string"}},
            "required": ["action", "thread"], "additionalProperties": False,
        },
    }


if sys.argv[1:] == ["describe"]:
    actions = [
        action("software", "search", "Search Void packages by name or description.", {
            "query": {"type": "string", "description": "Package name or description."},
            "limit": {"type": "integer", "minimum": 1, "maximum": 500},
        }, ["query"]),
        action("appearance", "set", "Change the desktop appearance.", {
            "theme": {"type": "string", "enum": ["dark", "light"]},
        }, ["theme"], mutates=True),
        action("snapshots", "list", "List system snapshots.", {}, [], needs_root=True),
    ]
    for index in range(508):
        actions.append(action("sensor", f"read-{index:03}", f"Read sensor {index:03}.", {
            "channel": {"type": "integer", "minimum": 0, "maximum": 127},
        }, ["channel"]))
    actions.append(action("services", "restart", "Restart a service.", {
        "name": {"type": "string", "minLength": 1, "maxLength": 255, "description": "The service's name."},
    }, ["name"], mutates=True, needs_root=True))
    print(json.dumps({"schema_version": 1, "actions": actions}, indent=2))
elif sys.argv[1:] == ["software", "search", "--json", "--input", "-"]:
    assert json.load(sys.stdin) == {"query": "editor", "limit": 2}
    print(json.dumps({"action": "software_search", "thread": os.environ["CROWBAR_THREAD_ID"]}))
else:
    sys.exit("Unexpected action")
