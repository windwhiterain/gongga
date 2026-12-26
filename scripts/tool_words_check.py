"""One place per word: a tool row states only what no function states.

A declared command's description and its arguments' sentences are the docstring's:
`ship/skills/<skill>/__init__.py`, read once into `schema.json` and asked of the
package's manifest. Its row in `ship/config/config.toml` therefore states none -- a
sentence there is a second copy of a docstring, and the copy is what drifts (a
parameter the docstring gained, `view`, was written only there and the model read a
bare name).

A row this repository carries itself (`exec`, `wait`, `gongga_cli`) has no function,
so its row is the one source and must word everything a model reads.

Reads the working tree: an uncommitted sentence in `ship/` is enough to pass, and a
code change in this repository is what triggers the hook that runs it.

Exit: 0 every row agrees with where its words live, 1 one does not.
"""

import os
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def load(path):
    with open(path, "rb") as source:
        return tomllib.load(source)


def problems(config, declaration):
    declared = {command["name"] for command in declaration.get("command", [])}
    found = []
    for name, row in (config.get("tool") or {}).items():
        command = row.get("cmd", name)
        parameters = row.get("parameters") or []
        if command in declared:
            if row.get("summary"):
                found.append(
                    f"[tool.{name}] states a summary; its command is declared, "
                    f"so the description is `{command}`'s docstring"
                )
            for parameter in parameters:
                if parameter.get("sentence"):
                    found.append(
                        f"[tool.{name}.parameters.{parameter.get('name')}] states a sentence; "
                        f"its command is declared, so the sentence is the docstring's"
                    )
            continue
        if not row.get("summary"):
            found.append(
                f"[tool.{name}] has no summary and its command is not declared: "
                f"nothing would describe it"
            )
        for parameter in parameters:
            if not parameter.get("sentence"):
                found.append(
                    f"[tool.{name}.parameters.{parameter.get('name')}] has no sentence"
                )
    return found


def main():
    config = load(os.path.join(ROOT, "ship", "config", "config.toml"))
    declaration = load(os.path.join(ROOT, "ship", "ship.toml"))
    found = problems(config, declaration)
    for problem in found:
        print(f"tool-words: {problem}", file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
