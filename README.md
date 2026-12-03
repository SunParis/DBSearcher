# DBSearcher

DBSearcher is a Rust agent that searches a web catalog from a natural-language request and saves each matching entry in its own directory. It runs on a headless Linux server with system CA certificates. The executable handles HTTP, HTML and JSON directly.

## Run a search

For a new installation, copy the example configuration to `llm.toml` and set the API URL, API key, model name and reasoning effort in its `[llm]` section. Git ignores the root-level `llm.toml`. [Example configuration](examples/llm.toml)

```sh
cargo build --release --locked
./target/release/dbsearcher \
  --llm-config ./llm.toml \
  --url https://books.toscrape.com/ \
  --query "Find the Travel book titled It's Only the Himalayas and save its description and product information." \
  --output ./books
```

The four flags above are required. The starting URL can be a listing, form, detail page or JSON endpoint. DBSearcher creates the output directory and any missing parents. In the query, specify which date matters when a record has multiple timestamps. Relative dates use the local time at the start of the search. Ranked queries depend on the order the catalog exposes.

- `--proxy` applies to catalog requests and accepts HTTP, HTTPS or SOCKS5 proxy URLs without credentials.
- For form login, set `DBSEARCHER_USERNAME` and `DBSEARCHER_PASSWORD` or pass `--username` and `--password` together.
- The model service must support OpenAI-compatible Chat Completions, `reasoning_effort` and JSON text replies. A bare host uses `/v1/chat/completions`. A base path gains `/chat/completions`. A full endpoint is also accepted.
- A model request gets an initial attempt and up to **10 retries** for connection or transfer failures, HTTP 408, 429 or 5xx. Backoff grows from one to sixteen seconds unless the service supplies a numeric `Retry-After`. The client sets no output token limit.
- The agent accepts a short explanation before a single JSON decision. An incomplete or ambiguous decision triggers a correction request.

## Diagnostics

Progress and warnings go to stderr with UTC timestamps. Each page has an ID and address. Decision turns and tool names show which operation was running when a retry, validation error or blocked branch occurred. Record paths and the final counts go to stdout.

Add `-v` or `--verbose` to include catalog HTTP methods and status codes, time to response headers, model request attempts and timings, decision and queue counts, source references and archive writes. The following command saves the diagnostic log during a search.

```sh
./target/release/dbsearcher --verbose --llm-config ./llm.toml \
  --url https://books.toscrape.com/ --query "Find books about hiking" \
  --output ./books 2>dbsearcher.log
```

HTTP request logs use the origin and path, omitting query strings and fragments. Model and form traffic is logged as operations and counts. Failure reasons can include site-specific text.

## Results

```text
books/
  It's Only the Himalayas/
    content.html
    metadata.json
```

Open `content.html` for the selected text, links and tables. The static archive omits scripts and external assets. `metadata.json` contains the original title, source URL, categories, labeled timestamps, match evidence and content identifier. Identical captures reuse their directories. Changed content and title collisions can produce suffixed directories.

A completed search prints the match and page counts and exits successfully, including for zero matches. A blocked or failed search exits with an error. Previously published records remain available.

## Catalog access

The agent follows same-origin links, submits GET and URL-encoded POST forms and keeps cookies for the run. For a “Load more” control, the model can read its attributes and scripts, open embedded JSON or call a source-declared GET endpoint with the site's cursor. For JavaScript applications the model can open headless Chromium, inspect the rendered list, fill a search field, click a result, scroll or return to the listing. Browser navigation uses one temporary profile for the run.

Some catalogs advertise a search interface through an OpenSearch description. The agent can read a same-origin description and use its GET query template to request HTML or JSON results. A template that returns only an application shell still needs a separate source for the actual records.

DBSearcher starts searches over HTTP. Chromium starts on demand using the `chromium` executable from PATH. Use `--chromium /absolute/path/to/chromium` for a different installation. On a browser failure DBSearcher revisits the current catalog URL with an HTTP GET and the most recently synchronized catalog cookies. A shell with no accessible records is an incomplete branch. Other queued pages still run. The logs identify the failed tool and the fallback.

### Optional SingleFile snapshots

Add `--single-file` to a search run from the repository root. After publishing a record's `content.html` and `metadata.json`, DBSearcher invokes `third_party/single-file-cli-bin/single-file-x86_64-linux` to capture the source URL into `page.html`. Install the Linux x86-64 executable from the SingleFile CLI release in that location and run the command below. The source submodule can stay empty. To run from another directory, supply the absolute binary path with `--single-file=/path/to/single-file`. [SingleFile CLI release](https://github.com/gildas-lormeau/single-file-cli/releases/tag/v2.31.0)

```sh
chmod +x third_party/single-file-cli-bin/single-file-x86_64-linux
```

SingleFile reopens the URL with catalog cookies and the configured proxy. Views held only in JavaScript memory may reopen differently. DBSearcher checks the snapshot for the selected record text before publishing it. A failed capture logs a warning and leaves the standard archive available. A missing or non-executable capture tool is skipped for the rest of the run.

The model sees page outlines, requested script excerpts and selected content, including records visible after login. The HTTP client supplies login credentials directly to the form.

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/catalog_e2e.py
```

The end-to-end fixture exercises login, retries, pagination and archive contents locally. To use a real model, add `--llm-config ./llm.toml`. The live-model scenarios use the release executable by default.

```sh
cargo build --release --locked
python3 tests/agent_cases.py --llm-config ./llm.toml
```

The capture integration suite uses a local catalog, a fixture model, system Chromium and the SingleFile executable. It includes a browser process crash, HTTP session recovery, inaccessible listings and failed or incorrect snapshots.

```sh
python3 -B tests/capture_e2e.py
```

The test scripts accept `--binary PATH`. The design notes describe the search loop and archive format. [Architecture](docs/architecture.md)
