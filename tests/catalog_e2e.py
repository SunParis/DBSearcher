"""Exercise the installed CLI with a private HTTP catalog and an optional live model."""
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

from run_config import read_model, write_config

QUERY = "Collect every Wetlands report published in 2024. Save the complete report and both dates."
USER = "catalog-reader"
PASSWORD = "fixture-credential"
PRIVATE_QUERY = "fixture-private-query"
REPORTS = {
    "marsh": ("Marsh Census", "2024-01-05", "2025-02-01"),
    "river": ("River Census", "2024-11-12", "2024-12-01"),
    "old": ("Meadow Census", "2023-04-01", "2024-09-01"),
}
LOGIN = """<h1>Catalog sign-in</h1><form method="post" action="/login">
<label>Account <input name="account"></label>
<input type="hidden" name="nonce" value="fixture-login-token"><label>Password <input type="password" name="password"></label><button>Sign in</button></form>"""
FILTER = """<h1>Report catalog</h1><form action="/results">
<label>Category <select name="category"><option value="">Choose category</option>
<option value="wet">Wetlands</option><option value="dry">Drylands</option></select></label>
<button>Search</button></form>"""
RESULTS = """<h1>Wetlands reports</h1><main>
<a href="/report/marsh">Marsh Census</a><a href="/report/old">Meadow Census</a>
<a href="/data/page2">Next page (JSON)</a></main>"""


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
        elif target.path == "/shell":
            self.send_body(f'<div id="app"></div><script src="/app.js?access={PRIVATE_QUERY}"></script>')
        elif target.path == "/app.js":
            self.send_body("Unavailable", 503, content_type="text/plain")
        elif target.path == "/directory":
            self.send_body('<head><link rel="search" type="application/opensearchdescription+xml" '
                           'href="/search.xml"></head><body><nav>Sign in</nav><main></main>'
                           '<script src="https://assets.example.test/app.js"></script></body>')
        elif target.path == "/search.xml":
            self.send_body('<OpenSearchDescription><Url rel="self" template="/directory"/><Url type="application/json" '
                           f'template="http://127.0.0.1:{self.server.server_port}/lookup?terms={{searchTerms}}"/>'
                           '</OpenSearchDescription>',
                           content_type="application/opensearchdescription+xml")
        elif target.path == "/lookup" and parse_qs(target.query) == {"terms": ["Wetlands & rivers"]}:
            self.send_body(json.dumps({"title": "Marsh Census", "url": "/report/marsh"}),
                           content_type="application/json", headers={"Set-Cookie": "session=active"})
        elif target.path == "/partial":
            self.send_body("""<h1>Wetlands reports</h1><p>Page 1 of 2</p>
                <a href="/report/marsh">Marsh Census</a>
                <button type="button" onclick="showNext()">Next page</button>""",
                headers={"Set-Cookie": "session=active; HttpOnly"})
        elif "session=active" not in self.headers.get("Cookie", ""):
            self.send_body(LOGIN)
        elif target.path == "/":
            self.send_body(FILTER)
        elif target.path == "/results" and parse_qs(target.query).get("category") == ["wet"]:
            self.send_body(RESULTS)
        elif target.path == "/data/page2":
            self.send_body(json.dumps({"category": "Wetlands", "reports": [
                {"title": "River Census", "url": "/report/river"}]}), content_type="application/json")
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
            if parse_qs(body) == {"account": [USER], "password": [PASSWORD], "nonce": ["fixture-login-token"]}:
                self.send_body("", 303, headers={"Location": "/", "Set-Cookie": "session=active; HttpOnly"})
            else:
                self.send_body("Incorrect credentials", 403)
            return
        if self.path != "/v1/chat/completions":
            self.send_body("", 404)
            return
        try:
            payload = json.loads(body)
            assert USER not in body and PASSWORD not in body and "fixture-login-token" not in body
            assert "max_tokens" not in payload and "max_completion_tokens" not in payload
            assert payload["reasoning_effort"] == "medium"
            assert self.headers["Authorization"] == "Bearer fixture-api-key"
            if self.server.reject_format and "response_format" in payload:
                self.server.format_rejections += 1
                self.send_body('{"error":{"param":"response_format","message":"Unsupported parameter"}}', 400)
                return
            if not self.server.reject_format:
                assert payload["response_format"] == {"type": "json_object"}
            if self.server.failures < 10:
                self.server.failures += 1
                self.send_body("Fixture model is busy", 503, headers={"Retry-After": "0"})
                return
            data = json.loads(payload["messages"][1]["content"])
            reply = json.dumps(decide(data))
            if urlsplit(data.get("url", "")).path == "/directory":
                assert len(payload["messages"]) == 2, "narration triggered an unnecessary correction"
                reply = "I’ll inspect the catalog’s search controls." + reply
            elif urlsplit(data.get("url", "")).path == "/partial":
                reply = "I’ll check the matches." + reply if len(payload["messages"]) > 2 else '{"records":'
            self.send_body(json.dumps({"choices": [{"message": {"content": reply}}]}),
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

    result = {"records": [], "links": [], "action": None, "blocked": None}
    path = urlsplit(data["url"]).path
    if path == "/directory":
        assert data["external_script_count"] == 1
        history = data["tool_history"]
        if not history:
            source = next(k for k, v in data["sources"].items() if v["label"] == "OpenSearch description")
            result["action"] = {"type": "read_source", "source": int(source), "find": "absent term"}
        elif len(history) == 1:
            assert history[0]["result"]["matched"] is False
            assert '/lookup?terms={searchTerms}' in history[0]["result"]["text"] and data["can_render"]
            result["action"] = {"type": "render"}
        elif len(history) == 2:
            assert data["http_fallback"] and not data["can_render"] and history[-1]["result"]["unchanged"]
            result["action"] = {"type": "get_data", "endpoint": "/directory"}
        elif len(history) == 3:
            assert history[-1]["result"]["unchanged"] and data["feed_url"].endswith("/directory")
            result["action"] = history[-1]["call"]
        else:
            assert history[-1]["result"]["already_called"]
            result["action"] = {"type": "get_data", "endpoint": "/lookup", "query": {"terms": "Wetlands & rivers"}}
    elif path == "/lookup":
        result["links"] = [{"id": ref("a .*?/report/marsh"), "context": "Wetlands report"}]
    elif data.get("script_shell"):
        if data["tool_history"]:
            reason = data["tool_history"][-1]["result"]["error"]
            assert "/app.js" in reason and "503" in reason and PRIVATE_QUERY not in reason
            result["blocked"] = "No usable catalog representation was available."
        else:
            result["action"] = {"type": "read_source", "source": int(next(iter(data["sources"])))}
    elif "Catalog sign-in" in outline:
        result["action"] = {"type": "login", "username": ref('input .*"account"'),
                            "password": ref('input .*"password"'), "submit": ref("button")}
    elif "Choose category" in outline:
        result["action"] = {"type": "search", "reason": "Filter by category", "fields": [{"id": ref("select"), "value": "wet"}],
                            "submit": ref("button")}
    elif "Wetlands reports" in outline or urlsplit(data["url"]).path == "/data/page2":
        result["links"] = [{"id": int(i), "context": "Wetlands report"}
                           for i in re.findall(r'#(\d+) a .*?/report/', outline)]
        if "script_control" in outline:
            result["blocked"] = "Page two requires a JavaScript-only control."
        elif "Next page" in outline:
            result["links"].append({"id": ref("a .*?/data/page2"), "context": "Wetlands reports, page two"})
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
        server.reject_format = False
        server.format_rejections = 0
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
    parser.add_argument("--config", type=Path, help="Use the [llm] table from this run file")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp, catalog() as server:
        base = f"http://127.0.0.1:{server.server_port}"
        config = Path(temp) / "run.toml"
        model = read_model(args.config) if args.config else {
            "url": base, "api-key": "fixture-api-key", "model-name": "fixture", "effort": "medium"
        }
        write_config(
            config, model, url=base, query=QUERY, output="new/records",
            username=USER, password=PASSWORD, verbose=True,
        )
        output = Path(temp) / "new" / "records"
        command = [args.binary.resolve(), "--config", config]
        env = os.environ.copy()
        # Exercise HTTP navigation with no browser or desktop available.
        env["PATH"] = temp
        for variable in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(variable, None)
        run = subprocess.run(command, env=env, capture_output=not args.config, text=True)
        assert not server.errors, server.errors
        assert run.returncode == 0, run.stderr
        if not args.config:
            assert server.failures == 10
            assert "retry=10 max_retries=10" in run.stderr
            assert "Sending catalog request" in run.stderr and "status=200" in run.stderr
            assert "Received model response" in run.stderr and "elapsed_ms=" in run.stderr
            assert 'tool{name="login"}' in run.stderr and "Requesting archive selection review" in run.stderr
            assert "Published record" in run.stderr and "Queue updated" in run.stderr
            requests = [json.loads(line.split(" body=", 1)[1]) for line in run.stderr.splitlines()
                        if "Sending model request attempt=" in line]
            replies = [json.loads(line.split(" body=", 1)[1]) for line in run.stderr.splitlines()
                       if "Received model response attempt=" in line]
            assert requests[0]["messages"][0]["role"] == "system"
            assert json.loads(requests[0]["messages"][1]["content"])["query"] == QUERY
            assert requests[:11] == [requests[0]] * 11
            assert len(requests) == len(replies) + 10
            assert "criteria" in json.loads(replies[0]["choices"][0]["message"]["content"])
            assert run.stderr.count("body=Fixture model is busy") == 10
            assert LOGIN in run.stderr and 'kind="http_json"' in run.stderr
            assert all(value not in run.stderr for value in (USER, PASSWORD, "fixture-api-key"))
            assert "Records matched: 2" in run.stdout and "DEBUG" not in run.stdout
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
        if not args.config:
            discovery_output = Path(temp) / "discovery"
            server.reject_format = True
            browser = Path(temp) / "failing-chromium"
            browser.write_text("#!/bin/sh\nexit 1\n")
            browser.chmod(0o755)
            flags = [
                args.binary.resolve(), "--model-url", base, "--api-key", "fixture-api-key",
                "--model-name", "fixture", "--effort", "medium", "--query", QUERY,
            ]
            discovery = [
                *flags, "--url", base + "/directory", "--output", discovery_output,
                "--chromium", browser,
            ]
            found = subprocess.run([*discovery, "--verbose"], env=env, capture_output=True, text=True)
            assert found.returncode == 0 and "Records matched: 1" in found.stdout, found.stderr
            assert (discovery_output / "Marsh Census" / "content.html").is_file()
            assert "requesting correction" not in found.stderr
            assert 'kind="source"' in found.stderr and "content=<OpenSearchDescription>" in found.stderr
            assert server.format_rejections == 1 and "Model endpoint declined JSON mode" in found.stderr
            assert "Control returned to an examined page" not in found.stderr and "Tool failed" not in found.stderr
            assert found.stderr.count("Chromium failed; falling back") == 1
            server.reject_format = False
            print("Verified JSON mode negotiation, source search misses and recovery on an unchanged HTTP shell.")
            for path, expected in [("/shell", set()), ("/partial", {"Marsh Census"})]:
                branch_output = Path(temp) / path[1:]
                branch = [*flags, "--url", base + path, "--output", branch_output]
                if path == "/partial":
                    branch.append("--verbose")
                run = subprocess.run(branch, env=env, capture_output=True, text=True)
                assert run.returncode != 0 and "search incomplete" in run.stderr, run.stderr
                assert " WARN " in run.stderr and "Search failed" in run.stderr
                if path == "/shell":
                    assert " DEBUG " not in run.stderr
                    line = next(line for line in run.stderr.splitlines() if "Tool failed" in line)
                    assert "page{id=1 " in line and "/shell" in line and "decision{turn=1}" in line
                    assert 'tool{name="read_source"}' in line and "/app.js" in line and "503" in line
                    assert PRIVATE_QUERY not in run.stderr
                else:
                    assert "requesting correction" in run.stderr
                    replies = [json.loads(line.split(" body=", 1)[1])["choices"][0]["message"]["content"]
                               for line in run.stderr.splitlines() if "Received model response attempt=" in line]
                    assert '{"records":' in replies and any(r.startswith("I’ll check the matches.") for r in replies)
                    assert "JSON validation failed" in run.stderr
                assert {p.name for p in branch_output.iterdir() if p.is_dir()} == expected
            assert not server.errors, server.errors
            print("Verified incomplete searches for a script shell and inaccessible pagination.")


if __name__ == "__main__":
    main()
