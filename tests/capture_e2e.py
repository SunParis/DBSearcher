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


def config(root, url):
    path = root / "model.toml"
    path.write_text(f'[llm]\nurl="{url}"\napi-key="fixture-api-key"\nmodel-name="fixture"\neffort="medium"\n')
    return path


def run(binary, config, url, output, *options):
    result = subprocess.run([binary, "--llm-config", config, "--url", url, "--output", output,
                             "--query", QUERY, *options], capture_output=True, text=True, timeout=180,
                            env=dict(os.environ, DBSEARCHER_USERNAME=USER, DBSEARCHER_PASSWORD=PASSWORD))
    return result


def archives(binary, root, chromium, single_file):
    with catalog() as server:
        url = f"http://127.0.0.1:{server.server_port}"
        model = config(root, url)
        for case in ("missing", "permission", "failed", "login", "success"):
            program = root / case
            if case == "success":
                program = single_file
            elif case != "missing":
                body = "exit 7" if case == "failed" else "echo '<html><body>Sign in</body></html>'"
                program.write_text("#!/bin/sh\n" + body + "\n")
                program.chmod(0o644 if case == "permission" else 0o755)
            output = root / ("output-" + case)
            result = run(binary, model, url, output, "--single-file", program, "--chromium", chromium)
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

    def respond(self, body, mime="text/html"):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/":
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
            return {"criteria": QUERY, "limit": None}
        path = urlsplit(data["url"]).path
        outline = data["outline"]
        result = {"records": [], "links": [], "action": None, "blocked": None}

        def ref(tag):
            return int(re.search(r"#(\d+) " + tag + r"\b", outline)[1])

        if path == "/":
            result["links"] = [{"id": int(i), "context": "Report"} for i in re.findall(r"#(\d+) a ", outline)]
        elif " article" in outline:
            title = next(t for t in ("Recovered report", "Rendered report", "Other report") if t in outline)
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


def browsing(binary, root, chromium):
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_port}"
            model = config(root, base)
            server.pid_file = root / "browser.pid"
            wrapper = root / "browser"
            wrapper.write_text(f'#!/bin/sh\necho $$ > {shlex.quote(str(server.pid_file))}\n'
                               f'exec {shlex.quote(chromium)} "$@"\n')
            wrapper.chmod(0o755)
            for mode in ("missing", "crash", "render"):
                server.mode, server.errors = mode, []
                program = root / "absent-chromium" if mode == "missing" else wrapper
                output = root / ("browser-" + mode)
                result = run(binary, model, base, output, "--chromium", program)
                assert not server.errors, server.errors
                assert (output / "Other report" / "metadata.json").is_file(), result.stderr
                if mode == "missing":
                    assert result.returncode != 0 and "search incomplete" in result.stderr, result.stderr
                else:
                    title = "Recovered report" if mode == "crash" else "Rendered report"
                    assert result.returncode == 0 and (output / title / "content.html").is_file(), result.stderr
                assert result.stderr.count("Chromium failed; falling back") == int(mode != "render"), result.stderr
                print(f"PASS Chromium {mode}", flush=True)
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
        browsing(options.binary.resolve(), Path(temp), chrome)
