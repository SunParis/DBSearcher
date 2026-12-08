"""Verify browser recovery and optional archives through the real DBSearcher CLI."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import shlex
import signal
import subprocess
import tempfile
from threading import Thread
from urllib.parse import urlsplit

from catalog_e2e import catalog, QUERY, USER, PASSWORD
from run_config import write_config


def run(binary, model_url, url, output, *options, query=QUERY):
    return subprocess.run(
        [
            binary, "--model-url", model_url, "--model-name", "fixture",
            "--api-key", "fixture-api-key", "--effort", "medium",
            "--url", url, "--output", output, "--query", query,
            "--username", USER, "--password", PASSWORD, *options,
        ],
        capture_output=True, text=True, timeout=180,
    )


def archives(binary, root, chromium, single_file):
    with catalog() as server:
        url = f"http://127.0.0.1:{server.server_port}"
        for case in ("missing", "permission", "failed", "login", "success"):
            program = root / case
            if case == "success":
                program = single_file
            elif case != "missing":
                body = "exit 7" if case == "failed" else "echo '<html><body>Sign in</body></html>'"
                program.write_text("#!/bin/sh\n" + body + "\n")
                program.chmod(0o644 if case == "permission" else 0o755)
            output = root / ("output-" + case)
            result = run(binary, url, url, output, "--single-file", program, "--chromium", chromium)
            assert result.returncode == 0 and "Records matched: 2" in result.stdout, result.stderr
            assert "Chromium failed" not in result.stderr and 'tool{name="render"}' not in result.stderr
            for title in ("River Census", "Marsh Census"):
                directory = output / title
                assert (directory / "metadata.json").exists()
                assert "Full field observations" in (directory / "content.html").read_text()
                if case == "success":
                    assert "Full field observations" in (directory / "page.html").read_text(), result.stderr
                else:
                    assert not (directory / "page.html").exists(), result.stderr
            expected = {"success": 0, "missing": 1, "permission": 1, "failed": 2, "login": 2}
            assert result.stderr.count("SingleFile failed") == expected[case], result.stderr
            print(f"PASS SingleFile {case}", flush=True)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, body, mime="text/html", cookies=()):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        for cookie in cookies:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_CONNECT(self):
        # The proxy fixture serves HTTP only, including when Chromium checks background services.
        self.send_response(502)
        self.end_headers()

    def do_GET(self):
        target = urlsplit(self.path)
        if target.hostname and target.hostname != "catalog.invalid":
            self.send_error(404)
            return
        path = target.path
        if path.startswith("/walk/"):
            step = int(path.split("/")[-1])
            self.respond(f'<p>Level {step}</p><a href="/walk/{step + 1}">Next level</a>')
        elif path == "/mixed":
            self.respond('<a href="/views#/list">Client catalog</a><a href="/feed">JSON records</a>')
        elif path == "/views":
            self.respond("""<main></main><script>
                function render() {
                    const main = document.querySelector("main");
                    if (location.hash === "#/list") {
                        document.cookie = "old=remove; Path=/";
                        sessionStorage.setItem("catalog","open");
                        main.innerHTML = '<a href="#/one">First detail</a><a href="#/two">Second detail</a>';
                    } else if (["#/one", "#/two"].includes(location.hash) &&
                               document.cookie.includes("new=active") && !document.cookie.includes("old=") &&
                               sessionStorage.getItem("catalog") === "open") {
                        main.innerHTML = "<article>Detail " + location.hash.slice(2) + "</article>";
                    }
                }
                render();
                window.addEventListener("hashchange",render);
            </script>""")
        elif path == "/feed":
            self.respond('{"title":"Feed report"}', "application/json",
                         ("old=; Path=/; Max-Age=0", "new=active; Path=/"))
        elif path == "/inline":
            self.respond("<article>First record</article><article>Second record</article>")
        elif path == "/":
            self.respond('<a href="/app">Report app</a><a href="/other">Other report</a>')
        elif path == "/app":
            if self.server.mode == "crash" and "reader=active" in self.headers.get("Cookie", ""):
                self.respond("<article>Recovered report</article>")
            else:
                self.respond("""<main></main><script>
                  document.cookie = "reader=active; Path=/";
                  const main = document.querySelector("main");
                  main.innerHTML = '<input type="search"><button>Find</button>';
                  main.querySelector("button").onclick = () => {
                    if (main.querySelector("input").value === "Wetlands")
                      main.innerHTML = '<button>Open report</button>';
                    main.querySelector("button").onclick = () => location.assign("/detail");
                  };
                </script>""")
        elif path == "/detail":
            self.respond("<article><h1>Rendered report</h1><p>Category: Wetlands</p>"
                         "<p>Published: 2024-05-06</p><p>Field notes: Eighteen reeds flowered in the northern marsh.</p></article>")
        elif path == "/other":
            self.respond("<article>Other report</article>")
        else:
            self.respond("")

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            self.send_response(404)
            self.end_headers()
            return
        try:
            messages = json.loads(self.rfile.read(int(self.headers["Content-Length"])))["messages"]
            data = json.loads(messages[1]["content"])
            decision = self.decide(data)
            self.respond(json.dumps({"choices": [{"message": {"content": json.dumps(decision)}}]}),
                         "application/json")
        except Exception as exc:
            self.server.errors.append(repr(exc))
            self.send_error(400)

    def decide(self, data):
        if "outline" not in data:
            return {"criteria": data["query"], "limit": 1 if data["query"] == "Save one record" else None}
        if data["rendered"]:
            assert not data["can_render"]
        path = urlsplit(data["url"]).path
        outline = data["outline"]
        result = {"records": [], "links": [], "action": None, "blocked": None}

        def ref(tag):
            return int(re.search(r"#(\d+) " + tag + r"\b", outline)[1])

        if path.startswith("/walk/"):
            if not data["rendered"]:
                result["action"] = {"type": "render"}
            elif self.server.mode == "stalled":
                result["action"] = {"type": "observe"}
            elif path.endswith("/3") or data["context"] == "Return to the first page":
                if path.endswith("/0"):
                    result["records"] = [{"title": "Level 0", "content": [ref("p")], "categories": [],
                                          "timestamps": [], "evidence": "Returned to the first page"}]
                else:
                    result["action"] = {"type": "back"}
                    result["context"] = "Return to the first page"
            else:
                result["action"] = {"type": "click", "id": ref("a")}
        elif path == "/inline":
            result["records"] = [{"title": title, "content": [int(i)], "timestamps": [], "categories": [],
                                  "evidence": title} for i, title in re.findall(r"#(\d+) article\n\s+(\w+ record)", outline)]
            assert len(result["records"]) == 2
        elif path == "/views" and not data["rendered"]:
            assert urlsplit(data["url"]).fragment == "/list"
            result["action"] = {"type": "render"}
        elif path == "/feed":
            assert not data["rendered"] and "Feed report" in outline
            result["records"] = [{"title": "Feed report", "content": [ref("article")], "timestamps": [],
                                  "categories": [], "evidence": "Feed report"}]
        elif path in ("/", "/mixed") or (path == "/views" and ' a ' in outline):
            result["links"] = [{"id": int(i), "context": "Report"} for i in re.findall(r"#(\d+) a ", outline)]
        elif " article" in outline:
            title = next(t for t in ("Recovered report", "Rendered report", "Other report", "Detail one", "Detail two") if t in outline)
            result["records"] = [{"title": title, "content": [ref("article")], "timestamps": [],
                                  "categories": [], "evidence": title}]
        elif not data["rendered"]:
            if data["can_render"]:
                result["action"] = {"type": "render"}
            # Exercise the runner's shell check when the model declares completion.
        elif self.server.mode == "crash":
            pid = int(self.server.pid_file.read_text())
            os.kill(pid, signal.SIGKILL)
            result["action"] = {"type": "observe"}
        elif "Open report" in outline:
            result["action"] = {"type": "click", "id": ref("button")}
        elif (data.get("previous_action") or {}).get("type") == "fill":
            result["action"] = {"type": "click", "id": ref("button")}
        else:
            result["action"] = {"type": "fill", "id": ref("input"), "value": "Wetlands"}
        return result


def inline_snapshots(binary, root, model, url):
    output = root / "inline-output"
    calls = root / "snapshot-calls"
    program = root / "inline-capture"
    for title in ("First record", "Second record"):
        program.write_text(f'#!/bin/sh\necho run >> {shlex.quote(str(calls))}\n'
                           f'echo "<article>{title}</article>"\n')
        program.chmod(0o755)
        result = run(binary, model, url, output, "--single-file", program)
        assert result.returncode == 0, result.stderr
        assert title in (output / title / "page.html").read_text()
        if title == "First record":
            assert not (output / "Second record" / "page.html").exists()
            assert (output / "Second record" / "content.html").exists()

    result = run(binary, model, url, output, "--single-file", program)
    assert result.returncode == 0, result.stderr
    assert calls.read_text().splitlines() == ["run", "run"]
    assert "First record" in (output / "First record" / "page.html").read_text()
    print("PASS shared capture with per-record validation and retry", flush=True)

    limited = root / "limited-output"
    program.write_text('#!/bin/sh\necho "<article>First record</article>"\n')
    result = run(binary, model, url, limited, "--single-file", program, query="Save one record")
    assert result.returncode == 0 and "Records matched: 1" in result.stdout, result.stderr
    assert (limited / "First record" / "page.html").is_file()
    assert not (limited / "Second record").exists()
    print("PASS archive and snapshot respect the record limit", flush=True)

    run_file = root / "capture.toml"
    write_config(
        run_file,
        {"url": model, "model-name": "fixture", "api-key": "fixture-api-key", "effort": "medium"},
        url=url, query="Save one record", output="config-output",
        **{"single-file": "./inline-capture"},
    )
    result = subprocess.run(
        [binary, "--config", run_file], capture_output=True, text=True, timeout=180
    )
    assert result.returncode == 0, result.stderr
    assert (root / "config-output" / "First record" / "page.html").is_file()
    print("PASS configuration-relative output and SingleFile executable", flush=True)


def browsing(binary, root, chromium, single_file):
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_port}"
            server.pid_file = root / "browser.pid"
            wrapper = root / "browser"
            wrapper.write_text(f'#!/bin/sh\necho $$ > {shlex.quote(str(server.pid_file))}\n'
                               f'exec {shlex.quote(chromium)} "$@"\n')
            wrapper.chmod(0o755)
            for mode in ("missing", "crash", "render"):
                server.mode, server.errors = mode, []
                program = root / "absent-chromium" if mode == "missing" else wrapper
                output = root / ("browser-" + mode)
                result = run(binary, base, base, output, "--chromium", program)
                assert not server.errors, server.errors
                assert (output / "Other report" / "metadata.json").is_file(), result.stderr
                if mode == "missing":
                    assert result.returncode != 0 and "search incomplete" in result.stderr, result.stderr
                    assert "Chromium unavailable; using HTTP catalog tools" in result.stderr
                    assert 'tool{name="render"}' not in result.stderr
                else:
                    title = "Recovered report" if mode == "crash" else "Rendered report"
                    assert result.returncode == 0 and (output / title / "content.html").is_file(), result.stderr
                assert result.stderr.count("Chromium failed; falling back") == int(mode == "crash"), result.stderr
                print(f"PASS Chromium {mode}", flush=True)
            output = root / "mixed"
            result = run(binary, base, base + "/mixed", output, "--chromium", chromium)
            assert result.returncode == 0 and not server.errors, (server.errors, result.stderr)
            for name in ("one", "two"):
                record = json.loads((output / f"Detail {name}" / "metadata.json").read_text())
                assert record["source_url"] == base + "/views#/" + name
            assert (output / "Feed report" / "content.html").exists()
            print("PASS mixed HTTP and browser queue, fragment routes and cookie handoff", flush=True)

            # Only the fixture proxy can serve this host. A loopback catalog would bypass Chromium's proxy.
            output = root / "proxied"
            result = run(binary, base, "http://catalog.invalid/app", output, "--proxy", base,
                         "--chromium", chromium, "--single-file", single_file, "--verbose")
            assert result.returncode == 0 and not server.errors, (server.errors, result.stderr)
            assert "Chromium failed" not in result.stderr, result.stderr
            assert 'kind="chromium_dom"' in result.stderr and 'kind="single_file"' in result.stderr
            assert (output / "Rendered report" / "page.html").read_text() in result.stderr
            for filename in ("content.html", "page.html"):
                assert "Eighteen reeds" in (output / "Rendered report" / filename).read_text()
            print("PASS HTTP, Chromium and SingleFile through an HTTP proxy", flush=True)

            inline_snapshots(binary, root, base, base + "/inline")
            output = root / "backtrack"
            result = run(binary, base, base + "/walk/0", output, "--chromium", chromium)
            assert result.returncode == 0 and (output / "Level 0" / "content.html").is_file(), result.stderr
            assert " WARN " not in result.stderr
            server.mode = "stalled"
            result = run(binary, base, base + "/walk/0", root / "stalled", "--chromium", chromium)
            assert result.returncode != 0 and "same page state three times" in result.stderr, result.stderr
            print("PASS backtracking through three visited pages and detection of a stalled control", flush=True)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/dbsearcher"))
    parser.add_argument("--single-file", type=Path, default=Path("third_party/single-file-cli-bin/single-file-x86_64-linux"))
    parser.add_argument("--chromium", default="chromium")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        chrome = shutil.which(options.chromium)
        assert chrome, "Chromium is required for this integration test"
        archives(options.binary.resolve(), Path(temp), chrome, options.single_file.resolve())
        browsing(options.binary.resolve(), Path(temp), chrome, options.single_file.resolve())
