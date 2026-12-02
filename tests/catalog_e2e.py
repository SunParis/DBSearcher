"""Exercise the installed CLI with Chromium, a private catalog, and an optional live model."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from threading import Thread
from urllib.parse import parse_qs, urlsplit

QUERY = "Collect every Wetlands report published in 2024. Save the complete report and both dates."
USER = "catalog-reader"
PASSWORD = "fixture-credential"
REPORTS = {
    "marsh": ("Marsh Census", "2024-01-05", "2025-02-01"),
    "river": ("River Census", "2024-11-12", "2024-12-01"),
    "old": ("Meadow Census", "2023-04-01", "2024-09-01"),
}
LOGIN = """<h1>Catalog sign-in</h1><form method="post" action="/login">
<label>Account <input name="account"></label>
<label>Password <input type="password" name="password"></label><button>Sign in</button></form>"""
FILTER = """<h1>Report catalog</h1><form action="/results">
<label>Category <select name="category"><option value="">Choose category</option>
<option value="wet">Wetlands</option><option value="dry">Drylands</option></select></label>
<button>Search</button></form>"""
RESULTS = """<h1>Wetlands reports</h1><main>
<a href="/report/marsh">Marsh Census</a><a href="/report/old">Meadow Census</a>
<button onclick="showNext()">Next page</button></main>
<script>function showNext() { document.querySelector('main').innerHTML =
'<p>Page 2 of 2</p><a href="/report/river">River Census</a>'; }</script>"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_body(self, body, status=200, content_type="text/html; charset=utf-8", headers=None):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        target = urlsplit(self.path)
        if target.path == "/favicon.ico":
            self.send_body("", 404)
        elif "session=active" not in self.headers.get("Cookie", ""):
            self.send_body(LOGIN)
        elif target.path == "/":
            self.send_body(FILTER)
        elif target.path == "/results" and parse_qs(target.query).get("category") == ["wet"]:
            self.send_body(RESULTS)
        elif target.path.startswith("/report/") and target.path[8:] in REPORTS:
            title, pub, update = REPORTS[target.path[8:]]
            self.send_body(f"""<article><h1>{title}</h1><p>Category: Wetlands</p>
                <p>Published: <time>{pub}</time></p><p>Updated: <time>{update}</time></p>
                <p>Full field observations for {title}.</p></article><footer>Other services</footer>""")
        else:
            self.send_body("<p>No matching reports.</p>")

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"])).decode()
        if self.path == "/login":
            if parse_qs(body) == {"account": [USER], "password": [PASSWORD]}:
                self.send_body("", 303, headers={"Location": "/", "Set-Cookie": "session=active; HttpOnly"})
            else:
                self.send_body("Incorrect credentials", 403)
            return
        if self.path != "/v1/chat/completions":
            self.send_body("", 404)
            return
        try:
            payload = json.loads(body)
            assert USER not in body and PASSWORD not in body
            assert "max_tokens" not in payload and "max_completion_tokens" not in payload
            assert payload["reasoning_effort"] == "medium"
            assert self.headers["Authorization"] == "Bearer fixture-api-key"
            if self.server.failures < 10:
                self.server.failures += 1
                self.send_body("", 503, headers={"Retry-After": "0"})
                return
            data = json.loads(payload["messages"][1]["content"])
            reply = decide(data)
            self.send_body(json.dumps({"choices": [{"message": {"content": json.dumps(reply)}}]}),
                           content_type="application/json")
        except Exception as error:
            self.server.errors.append(repr(error))
            self.send_body("", 400)


def decide(data):
    if "outline" not in data:
        return {"criteria": QUERY, "limit": None}
    outline = data["outline"]

    def ref(pattern):
        return int(re.search(r"#(\d+) " + pattern, outline)[1])

    result = {"records": [], "links": [], "action": None, "context": "", "blocked": None}
    if "Catalog sign-in" in outline:
        result["action"] = {"type": "login", "username": ref('input .*"account"'),
                            "password": ref('input .*"password"'), "submit": ref("button")}
    elif "Choose category" in outline:
        result["action"] = {"type": "search", "fields": [{"id": ref("select"), "value": "wet"}],
                            "submit": ref("button")}
    elif "Wetlands reports" in outline:
        result["links"] = [{"id": int(i), "context": "Wetlands report"}
                           for i in re.findall(r'#(\d+) a .*?/report/', outline)]
        if "Next page" in outline:
            result["action"] = {"type": "click", "id": ref("button")}
    else:
        key = urlsplit(data["url"]).path.split("/")[-1]
        title, published, updated = REPORTS[key]
        if published.startswith("2024"):
            result["records"] = [{"title": title, "content": [ref("article")], "categories": ["Wetlands"],
                                  "timestamps": [{"label": "Published", "value": published},
                                                 {"label": "Updated", "value": updated}],
                                  "evidence": f"Published on {published} in Wetlands."}]
    return result


@contextmanager
def catalog():
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.failures = 0
        server.errors = []
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/dbsearcher"))
    parser.add_argument("--llm-config", type=Path, help="Use a real model in place of the fixture model")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp, catalog() as server:
        base = f"http://127.0.0.1:{server.server_port}"
        config = Path(temp) / "model.toml"
        config.write_text(f'[llm]\nurl="{base}"\napi-key="fixture-api-key"\nmodel-name="fixture"\neffort="medium"\n')
        output = Path(temp) / "new" / "records"
        command = [args.binary.resolve(), "--llm-config", args.llm_config or config,
                   "--url", base, "--query", QUERY, "--output", output]
        env = dict(os.environ, DBSEARCHER_USERNAME=USER, DBSEARCHER_PASSWORD=PASSWORD)
        # Exercise the same headless launch on workstations and servers.
        for variable in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(variable, None)
        run = subprocess.run(command, env=env, check=False)
        assert not server.errors, server.errors
        run.check_returncode()
        if not args.llm_config:
            assert server.failures == 10
        assert {p.name for p in output.iterdir() if p.is_dir()} == {"Marsh Census", "River Census"}
        for key in ("marsh", "river"):
            title, published, updated = REPORTS[key]
            directory = output / title
            metadata = json.loads((directory / "metadata.json").read_text())
            assert metadata["title"] == title and metadata["source_url"] == base + "/report/" + key
            assert {date["value"] for date in metadata["timestamps"]} == {published, updated}
            html = (directory / "content.html").read_text()
            assert f"Full field observations for {title}." in html
            assert "Other services" not in html
        print("Verified both complete records and both timestamp types.")


if __name__ == "__main__":
    main()
