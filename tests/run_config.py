"""Build complete run files for local catalogs with fixture or live models."""

import json
import tomllib


def read_model(path):
    with path.open("rb") as source:
        return tomllib.load(source)["llm"]


def write_config(path, model, **settings):
    """Write the scalar run settings and the model table to a temporary file."""
    lines = [
        f"{name} = {json.dumps(value, ensure_ascii=False)}"
        for name, value in settings.items()
    ]
    lines.extend(("", "[llm]"))
    lines.extend(
        f"{name} = {json.dumps(value, ensure_ascii=False)}"
        for name, value in model.items()
    )
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
