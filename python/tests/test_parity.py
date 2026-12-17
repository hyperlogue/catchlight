"""Every protocol command is reachable from Python through a method of its
own: a `Client` or `Builder` method that sends it, or sends the edit op of
the same tag. `send` and `send_with` take any command and do not count.
The CLI's half is `crates/xtask/src/parity.rs`."""

from __future__ import annotations

import ast
import typing
from pathlib import Path

import catchlight
from catchlight.protocol_gen import EDIT_OP_VARIANTS, Command

# Commands no method sends, each with why.
INTERNAL: dict[str, str] = {}

GENERIC = {"send", "send_with", "_wire", "_expect", "_record"}
SOURCES = ("client.py", "builder.py")
OWNERS = {"Client", "Builder"}


def commands() -> dict[str, str]:
    """Each command's tag, by its class's name."""
    return {cls.__name__: cls.CMD for cls in typing.get_args(Command)}


def reached() -> set[str]:
    """The tags the methods of `Client` and `Builder` send."""
    by_class = {**commands(), **{op.__name__: tag for tag, op in EDIT_OP_VARIANTS.items()}}
    package = Path(catchlight.__file__).parent
    found: set[str] = set()
    for source in SOURCES:
        tree = ast.parse((package / source).read_text())
        for owner in tree.body:
            if not (isinstance(owner, ast.ClassDef) and owner.name in OWNERS):
                continue
            for method in owner.body:
                if not isinstance(method, ast.FunctionDef) or method.name in GENERIC:
                    continue
                for node in ast.walk(method):
                    if (
                        isinstance(node, ast.Call)
                        and isinstance(node.func, ast.Name)
                        and node.func.id in by_class
                    ):
                        found.add(by_class[node.func.id])
                    # `command = EditValidate if validate else EditApply`.
                    if isinstance(node, ast.IfExp):
                        for branch in (node.body, node.orelse):
                            if isinstance(branch, ast.Name) and branch.id in by_class:
                                found.add(by_class[branch.id])
    return found


def gaps(tags: dict[str, str], sent: set[str], internal: dict[str, str]) -> str:
    """What the client lacks, and stale `INTERNAL` entries; empty when
    nothing is wrong. `tags` is each tag's class name."""
    lines: list[str] = []
    missing = sorted(tag for tag in tags if tag not in sent and tag not in internal)
    if missing:
        lines.append(f"the Python client has no method that sends these {len(missing)} commands:")
        lines += [f"  {tag} ({tags[tag]})" for tag in missing]
        lines.append("Add a Client method for each, or list it in INTERNAL with why.")
    for tag in sorted(internal):
        if tag not in tags:
            lines.append(f"INTERNAL lists {tag}, which is no command")
        elif tag in sent:
            lines.append(f"INTERNAL lists {tag}, which a method now sends; take it off")
    return "\n".join(lines)


def test_every_command_has_a_method_of_its_own() -> None:
    tags = {tag: name for name, tag in commands().items()}
    problems = gaps(tags, reached(), INTERNAL)
    assert not problems, "\n" + problems


def test_a_missing_command_and_a_stale_entry_are_named() -> None:
    tags = {"node_add": "NodeAdd", "node_delete": "NodeDelete"}
    problems = gaps(tags, {"node_delete"}, {"node_delete": "why", "nope": "why"})
    assert "  node_add (NodeAdd)" in problems
    assert "lists node_delete, which a method now sends" in problems
    assert "lists nope, which is no command" in problems
