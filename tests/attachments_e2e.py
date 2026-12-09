"""Exercise per-record attachment decisions with a fixture or a configured live model."""
import argparse
from collections import Counter
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import subprocess
import tempfile
from threading import Thread
from urllib.parse import urlsplit

from run_config import read_model, write_config


PAGE = """<head><base href="/assets/"></head><body>
<article><h1>Marsh Census</h1><section><h2>Tables accompanying this census</h2>
<a href="17">Sheet B</a><a href="18">Sheet C</a></section>
<p>Bibliography: <a download href="citation.pdf">Prior survey</a></p></article>
<article><h1>River Census</h1><section><h2>Observer materials</h2>
<a download="notes.txt" href="19" aria-label="Field notes"></a>
<a href="test.js">test.js</a>
<p>Field boundaries supplied with this census: <a href="FILE_HOST/files/91?download=true">Download</a></p></section></article></body>"""
QUERY = "Archive the Marsh Census and River Census entries with their complete contents."
SCRIPT = "// River census – field units\r\nexport const units = 'metres';\r\n"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, body, media_type, headers=()):
        self.send_response(200)
        self.send_header("Content-Type", media_type)
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/":
            self.respond(PAGE.replace("FILE_HOST", self.server.file_host), "text/html", [("Set-Cookie", "reader=active; Path=/")])
            return
        if path == "/rendered":
            self.respond('<base href="/assets/"><main></main><script>document.querySelector("main").innerHTML = '
                         + json.dumps(PAGE.split("<body>")[1].split("</body>")[0].replace(
                             "FILE_HOST", self.server.file_host)) + ";</script>", "text/html",
                         [("Set-Cookie", "reader=active; Path=/")])
            return
        if not path.startswith("/assets/"):
            self.send_error(404)
            return
        self.server.requests[path] += 1
        if "reader=active" not in self.headers.get("Cookie", ""):
            self.send_error(403)
        elif path in ("/assets/17", "/assets/18"):
            if path == "/assets/18" and self.server.truncate:
                self.respond("partial", "text/csv", [("Content-Length", "999")])
            else:
                self.respond("count\n" + path[-2:], "text/csv", [
                    ("Content-Disposition", "attachment; filename*=UTF-8''..%2Ffield%20tables.csv")
                ])
        elif path == "/assets/19":
            self.respond("Logged observations", "application/octet-stream")
        elif path == "/assets/test.js":
            self.send_response(302)
            self.send_header("Location", self.server.file_host + "/files/20")
            self.end_headers()
        else:
            self.send_error(404)

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        data = json.loads(payload["messages"][1]["content"])
        if "outline" in data:
            decision = {"records": [], "links": [], "action": None, "blocked": None}
            if data["url"].endswith("/rendered") and not data["rendered"]:
                decision["action"] = {"type": "render"}
            else:
                outline = data["outline"]
                articles = re.findall(r"#(\d+) article\b", outline)
                for title, article in zip(("Marsh Census", "River Census"), articles, strict=True):
                    decision["records"].append({
                        "title": title, "content": [int(article)], "categories": [],
                        "timestamps": [], "evidence": title,
                    })
                if data["expand_attachments"]:
                    # The same attachment can be proposed as a navigation target as well.
                    file_id = re.search(r'#(\d+) a .*?/assets/17"', outline)[1]
                    decision["links"] = [{"id": int(file_id), "context": "Accompanying table"}]
        elif "html" in data:
            self.server.reviews.append(data["html"])
            decision = {"attachment_links": [
                link["id"] for link in data["links"] if not link["href"].endswith("citation.pdf")
            ]}
        else:
            decision = {"criteria": QUERY, "limit": 2}
        self.respond(json.dumps({"choices": [{"message": {"content": json.dumps(decision)}}]}),
                     "application/json")


class FileHandler(Handler):
    def do_GET(self):
        self.server.requests[self.path] += 1
        if self.headers.get("Cookie") or self.headers.get("Authorization"):
            self.send_error(403)
        elif self.path == "/files/20":
            self.respond(SCRIPT, "application/javascript", [("Content-Disposition", "attachment; filename=test.js")])
        elif self.path == "/files/91?download=true":
            self.respond('{"type":"FeatureCollection","features":[]}', "application/geo+json", [
                ("Content-Disposition", "attachment; filename=boundaries.geojson")
            ])
        else:
            self.send_error(404)


@contextmanager
def serve(handler):
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def check(binary, config, root, server, live):
    base = f"http://127.0.0.1:{server.server_port}"
    model = read_model(config) if live else {
        "url": base, "api-key": "fixture", "model-name": "fixture", "effort": "medium"
    }

    def run(page, output, enabled):
        settings = {"expand-attachments": True} if enabled else {}
        run_file = root / "run.toml"
        write_config(run_file, model, url=base + page, query=QUERY, output=output, **settings)
        result = subprocess.run([binary, "--config", run_file], capture_output=True, text=True, timeout=300)
        assert result.returncode == 0, result.stderr
        return result.stderr

    pages = ["/"] if live else ["/", "/rendered"]
    for page in pages:
        output = "http" if page == "/" else "browser"
        server.requests.clear()
        server.reviews = []
        server.truncate = False
        marsh = root / output / "Marsh Census"
        river = root / output / "River Census"
        if not live:
            run(page, output, False)
            assert not server.reviews and not server.requests and not (marsh / "attachments").exists()
            server.truncate = True
            log = run(page, output, True)
            assert "Attachment download failed" in log
            assert sorted(server.reviews) == sorted((r / "content.html").read_text() for r in (marsh, river))
            assert (marsh / "content.html").is_file() and (river / "content.html").is_file()
            assert len(list((marsh / "attachments").iterdir())) == 1
            server.truncate = False
        run(page, output, True)
        assert {f.read_text() for f in (marsh / "attachments").glob("*-field tables.csv")} == {
            "count\n17", "count\n18"
        }
        assert [f.read_text() for f in (river / "attachments").glob("*-notes.txt")] == [
            "Logged observations"
        ]
        scripts = list((river / "attachments").glob("*-test.js"))
        assert len(scripts) == 1 and scripts[0].read_bytes() == SCRIPT.encode(), (
            server.requests, (river / "content.html").read_text()
        )
        assert scripts[0].stat().st_mode & 0o111 == 0
        boundaries, = (river / "attachments").glob("*-boundaries.geojson")
        assert json.loads(boundaries.read_bytes()) == {"type": "FeatureCollection", "features": []}
        expected = {"/assets/17": 1, "/assets/18": 1 if live else 2, "/assets/19": 1,
                    "/assets/test.js": 1, "/files/20": 1, "/files/91?download=true": 1}
        assert server.requests == expected, server.requests
        if not live:
            run(page, output, True)
            assert server.requests == expected
        print(f"Verified record-scoped attachments for {output} with {'live' if live else 'fixture'} model.",
              flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/dbsearcher"))
    parser.add_argument("--config", type=Path, help="Use a real model to identify attachments in the HTTP fixture")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp, serve(Handler) as server, serve(FileHandler) as files:
        server.requests = files.requests = Counter()
        server.file_host = f"http://localhost:{files.server_port}"
        check(args.binary.resolve(), args.config, Path(temp), server, bool(args.config))
