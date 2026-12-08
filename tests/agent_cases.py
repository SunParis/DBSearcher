"""Evaluate the CLI using a real model and independently specified catalog answers."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from dataclasses import dataclass
from html import escape, unescape
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
from threading import Thread

from run_config import read_model, write_config


@dataclass
class Case:
    name: str
    routes: dict
    expected: tuple
    incomplete: bool = False
    once: tuple = ()


NOTES = {
    "Tidal Pools": "At low tide we counted 18 juvenile crabs in the eastern pool. Salinity measured 27 parts per thousand.",
    "Eastern Fen": "Three transects yielded 42 flowering sedges. Water stood 8 cm above the north observation stake.",
    "Reed Beds": "Observers recorded two nesting pairs of reed warblers. The occupied stems averaged 1.6 metres high.",
    "Old Marsh": "The south boardwalk was flooded at the morning reading. Six herons roosted along the channel.",
}


def record(title, year="2024"):
    return {"title": title, "category": "Wetlands", "published": year + "-05-12",
            "field_notes": NOTES[title]}


def article(row):
    return (f'<article><h2>{escape(row["title"])}</h2><p>Category: {row["category"]}</p>'
            f'<p>Published: {row["published"]}</p><p>{escape(row["field_notes"])}</p></article>')


def cases():
    first, second, third, old = (record("Tidal Pools"), record("Eastern Fen"),
                                 record("Reed Beds"), record("Old Marsh", "2022"))
    one, two, three = (r["title"] for r in (first, second, third))
    endpoint = "/feeds/" + secrets.token_hex(4)
    key = "position_" + secrets.token_hex(2)
    cursors = [secrets.token_hex(5), secrets.token_hex(5)]
    api_paths = [endpoint + "?" + key + "=" + value for value in cursors]
    script = 'async function loadMore(control) { const u = new URL("' + endpoint + '", location.href);' + \
        f' u.searchParams.set("{key}",control.dataset.after); const result = await (await fetch(u)).json();' + \
        ' render(result.records); control.dataset.after = result.continuation || ""; control.hidden = !result.continuation; }'
    return [
        Case("inline-html", {"/": article(old) + article(first)}, (one,)),
        Case("split-content", {"/": '<h1>Tidal Pools</h1><p>Wetlands report. Published: 2024-05-12</p>'
             f'<div><h2>Field notes</h2></div><p>{NOTES[one]}</p>'
             '<h3>Related reports</h3><p>Related report: Old Marsh (2022).</p>'}, (one,)),
        Case("embedded-json", {"/": '<h1>Catalog</h1><script type="application/json">' +
             json.dumps({"reports": [first, old, second]}) + '</script>'}, (one, two)),
        Case("script-shell", {"/": '<div id="root"></div><script src="/listing.js"></script>',
             "/listing.js": ('text/javascript', 'const entries = ' + json.dumps([old, third]) +
                             '; render(entries);')}, (three,), once=("/listing.js",)),
        Case("opensearch", {
            "/": '<head><link rel="search" type="application/opensearchdescription+xml" href="/search.xml"></head>'
                 '<body><nav>Sign in</nav><div id="results"></div><script src="/app.js"></script></body>',
            "/app.js": ("application/javascript", "startApp();"),
            "/search.xml": ("application/opensearchdescription+xml",
                            '<OpenSearchDescription><Description>Search by category name</Description>'
                            '<Url type="application/json" template="/records?category={searchTerms}"/>'
                            '</OpenSearchDescription>'),
            "/records?category=Wetlands": {"reports": [first, old]},
        }, (one,), once=("/search.xml", "/records?category=Wetlands")),
        Case("cursor", {"/": article(first) + f'<button data-after="{cursors[0]}" onclick="loadMore(this)">Load more reports</button>'
                        '<script src="/reader.js"></script>',
             "/reader.js": ("application/javascript", script),
             api_paths[0]: {"records": [second, old], "continuation": cursors[1]},
             api_paths[1]: {"records": [third], "continuation": None}}, (one, two, three), once=("/reader.js", *api_paths)),
        Case("duplicate-links", {"/": '<a href="/one">Tidal Pools</a><a href="/next">Next</a>',
             "/one": article(first), "/next": '<a href="/one">Tidal Pools</a><a href="/two">Eastern Fen</a>',
             "/two": article(second)}, (one, two), once=("/one", "/next", "/two")),
        Case("empty", {"/": "<h1>Wetlands reports</h1><p>No reports have been published.</p>"}, ()),
        Case("incomplete", {"/": article(first) + '<p>Page 1 of 2</p><button onclick="reader.next()">Load more reports</button>'
             '<script src="/reader.js"></script>', "/reader.js": (503, "text/plain", "Reader unavailable")},
             (one,), incomplete=True),
    ]


@contextmanager
def serve(routes):
    visits = Counter()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            visits[self.path] += 1
            item = routes.get(self.path, (404, "text/plain", "Resource unavailable"))
            status, mime = 200, "text/html"
            if isinstance(item, dict):
                mime, body = "application/json", json.dumps(item)
            elif isinstance(item, tuple) and len(item) == 3:
                status, mime, body = item
            elif isinstance(item, tuple):
                mime, body = item
            else:
                body = item
            self.send_response(status)
            self.send_header("Content-Type", mime + "; charset=utf-8")
            self.end_headers()
            self.wfile.write(body.encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/", visits
        finally:
            server.shutdown()
            thread.join()


def run(case, binary, model):
    with tempfile.TemporaryDirectory() as temp, serve(case.routes) as (url, visits):
        output = Path(temp) / "records"
        query = "Save all Wetlands reports published in 2024, including the full field notes for each report."
        config = Path(temp) / "run.toml"
        write_config(config, model, url=url, query=query, output=str(output))
        result = subprocess.run(
            [binary, "--config", config], capture_output=True, text=True,
            env=dict(os.environ, PATH=temp), timeout=600,
        )
        try:
            if case.incomplete:
                assert result.returncode != 0 and "search incomplete" in result.stderr, result.stderr
            else:
                assert result.returncode == 0, result.stderr
            dirs = {p.name: p for p in output.iterdir() if p.is_dir()}
            assert set(dirs) == set(case.expected), (set(dirs), case.expected)
            for title, path in dirs.items():
                html = unescape((path / "content.html").read_text())
                metadata = json.loads((path / "metadata.json").read_text())
                assert NOTES[title] in html, title
                assert metadata["title"] == title
                assert any(t["value"] == "2024-05-12" for t in metadata["timestamps"]), metadata
                for other in {"Tidal Pools", "Eastern Fen", "Reed Beds", "Old Marsh"} - {title}:
                    assert NOTES[other] not in html, (title, other)
            assert all(visits[path] == 1 for path in case.once), visits
        except AssertionError as error:
            raise AssertionError(f"{case.name}: {error}\n{result.stderr}\nRequests: {visits}") from error
        print(f"PASS {case.name}: {len(dirs)} records, {sum(visits.values())} catalog requests", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/dbsearcher"))
    parser.add_argument("--config", type=Path, required=True, help="Run file supplying [llm]")
    scenarios = cases()
    parser.add_argument("--case", action="append", choices=[c.name for c in scenarios])
    args = parser.parse_args()
    selected = [c for c in scenarios if not args.case or c.name in args.case]
    model = read_model(args.config)
    failures = []
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = [pool.submit(run, c, args.binary.resolve(), model) for c in selected]
        for job in jobs:
            try:
                job.result()
            except Exception as error:
                failures.append(str(error))
    if failures:
        raise SystemExit("\n".join(failures))


if __name__ == "__main__":
    main()
