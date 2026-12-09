# DBSearcher

DBSearcher is a Rust agent that searches a web catalog from a natural-language request and saves each matching entry in its own directory. It runs on a headless Linux server with system CA certificates. The executable handles HTTP, HTML and JSON directly.

## Run a search

Pass one complete TOML file with `--config`, or supply all required settings as flags. Mixing `--config` with any run flag, including `--verbose`, exits with status 2 before the file is opened or a search starts.

```sh
cargo build --release --locked
cp examples/run.toml run.toml
# Edit run.toml to set the catalog, query, output and model settings.
./target/release/dbsearcher --config run.toml
```

The file puts `url`, `query` and `output` at the top level, with the model endpoint, name, key and reasoning effort under `[llm]`. To migrate an old model file, keep its `[llm]` section and insert the search settings above it. Git ignores the root-level `run.toml` and `test.toml`. [Example configuration](examples/run.toml)

The same search can be started entirely with flags.

```sh
./target/release/dbsearcher \
    --url https://books.toscrape.com/ \
    --query "Find the Travel book titled It's Only the Himalayas and save its description and product information." \
    --output ./books \
    --model-url https://api.openai.com/v1 \
    --model-name your-model \
    --api-key "$MODEL_API_KEY" \
    --effort medium
```

Both modes require all seven settings. Relative output and executable paths in TOML resolve from the file's directory. Relative paths supplied as flags resolve from the working directory. Bare executable names such as `chromium` use PATH.

The starting URL can be a listing, form, detail page or JSON endpoint. DBSearcher creates the output directory and any missing parents. In the query, specify which date matters when a record has multiple timestamps. Relative dates use the local time at the start of the search. Ranked queries depend on the order the catalog exposes.

- `proxy` or `--proxy` applies to catalog requests and accepts HTTP, HTTPS or SOCKS5 proxy URLs without credentials.
- For form login, supply both `username` and `password` in the file or both `--username` and `--password` as flags.
- The model service must support OpenAI-compatible Chat Completions, `reasoning_effort` and JSON text replies. A bare host uses `/v1/chat/completions`. A base path gains `/chat/completions`. A full endpoint is also accepted.
- A model request gets an initial attempt and up to **10 retries** for connection or transfer failures, HTTP 408, 429 or 5xx. Backoff grows from one to sixteen seconds unless the service supplies a numeric `Retry-After`. The client sets no output token limit.
- The client requests JSON object mode for planning and inspection. If the endpoint rejects the format parameter, the client uses text replies for the rest of the run. It accepts a short explanation before a single JSON decision. An incomplete or ambiguous decision triggers a correction request.

## Diagnostics

Progress and warnings go to stderr with UTC timestamps. Each page has an ID and address. Decision turns and tool names show which operation was running when a retry, validation error or blocked branch occurred. Record paths and the final counts go to stdout.

Set `verbose = true` at the top of the TOML file, or add `-v` or `--verbose` in flag mode, to print each model request body and raw response body to stderr, including retries, malformed replies and correction requests. Each page capture includes the URL, byte count and full text. The `kind` field identifies HTTP HTML, HTTP JSON, a fetched script or description, Chromium's rendered DOM projection, or a SingleFile HTML snapshot. HTTP error responses include their bodies when available.

```sh
./target/release/dbsearcher --config run.toml 2>dbsearcher.log
```

Verbose logs can contain full query strings, hidden form values and records visible after login. Authorization headers, cookie headers and submitted login forms are excluded from request logging.

## Results

```text
books/
  It's Only the Himalayas/
    content.html
    metadata.json
    page.html       # Optional SingleFile snapshot
    attachments/    # Optional files selected by the model
      2-field notes.csv
```

Open `content.html` for the selected text, links and tables. The static archive omits scripts and external assets. `metadata.json` contains the original title, source URL, categories, labeled timestamps, match evidence and content identifier. Identical captures reuse their directories. Changed content and title collisions can produce suffixed directories.

A completed search prints the match and page counts and exits successfully, including for zero matches. A blocked or failed search exits with an error. Previously published records remain available.

### Optional attachments

Attachment downloads are off by default. Set `expand-attachments = true` above `[llm]` in the run file, or add `--expand-attachments` in flag mode. During archive review, the model identifies supporting files for each entry from its headings, captions, link labels and surrounding text. For example, it can select “Sheet B” in a census report and leave a reference to a previous census in the bibliography. A `download` attribute provides a clue. The model chooses which links to request.

DBSearcher downloads selected same-origin HTTP(S) links using the catalog session and proxy. It supports PDF, TXT, CSV, TSV, DOCX, XLSX, ODT, ODS, PNG, JPEG, GIF, WebP and JavaScript source files (`.js`, `.mjs`, `.cjs`). The downloader saves scripts as ordinary files without executing them. The model retains references to files identified as security vulnerability reproducers or exploits. Browser controls can reveal links, but a button that transfers a file without exposing a link is outside the current download path.

Each file goes under `<record>/attachments/`. Its numeric prefix identifies the link position in the selected HTML, so two files named `notes.csv` can coexist. The response can supply a filename for a URL such as `/files/17`. A failed transfer logs a warning. A later run on the same capture can fill in the missing file and reuse completed downloads.

## Catalog access

Every search starts over HTTP. The agent follows same-origin links, submits GET and URL-encoded POST forms, and reads embedded JSON. For a “Load more” control, it can inspect the site's scripts and call the declared endpoint with the next cursor. It can also use a same-origin OpenSearch GET template to find HTML or JSON results.

For a listing or control that needs JavaScript, the model can open headless Chromium, fill fields, click, scroll and revisit the listing. Install `chromium` on PATH or pass `--chromium /absolute/path/to/chromium`. Links from the rendered listing reopen in the same browser session, including URLs such as `/issues#/123`. Links queued from an HTTP page continue over HTTP.

If the Chromium executable is missing or lacks execute permission, DBSearcher logs that HTTP tools are available and the model can use them immediately. If an attempted browser operation fails, DBSearcher retries the page over HTTP with the last synchronized catalog cookies. If the HTTP sources expose only an application shell, the agent reports an incomplete branch and continues the queue.

Both modes support login through a same-origin POST form. The model selects the controls and DBSearcher supplies the credentials. The model receives the page outline and selected content, including records visible after login.

### Optional SingleFile snapshots

To add `page.html`, install the Linux x86-64 executable from the SingleFile CLI release at `third_party/single-file-cli-bin/single-file-x86_64-linux` and make it executable. In TOML, set `single-file = true` to use the default executable relative to the configuration file, or set `single-file = "/path/to/single-file"`. Omitting the setting or using `false` disables snapshots. In flag mode use `--single-file` for the default or `--single-file=/path/to/single-file` for another executable. The source submodule can stay empty. [SingleFile CLI release](https://github.com/gildas-lormeau/single-file-cli/releases/tag/v2.31.0)

```sh
chmod +x third_party/single-file-cli-bin/single-file-x86_64-linux
```

SingleFile opens the URL in its own headless browser with the catalog cookies and proxy. A view held only in JavaScript memory may reopen differently. Records selected together share one capture. Each gets a snapshot only if the capture contains its selected text. A failed capture logs a warning and leaves the standard archive available. A later run can fill in a missing snapshot. If the SingleFile executable is missing or lacks execute permission, DBSearcher skips it for the rest of the run.

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo build --release --locked
python3 -B tests/catalog_e2e.py --binary target/release/dbsearcher
```

The end-to-end fixture exercises HTTP login, model retries, pagination and archive contents locally. For additional HTTP scenarios against a real model, run the command below. It reads the run file’s `[llm]` table and uses local catalogs and an empty PATH to exercise the built-in HTTP tools.

```sh
python3 -B tests/agent_cases.py --config ./run.toml
```

The capture suite uses local catalogs, a fixture model, Chromium and the SingleFile executable. It checks browser crashes and HTTP recovery, mixed HTTP and browser links, fragment navigation and snapshot reuse. A proxy-only catalog verifies that HTTP requests, rendered navigation and SingleFile captures can all reach the same catalog through the configured proxy.

```sh
python3 -B tests/capture_e2e.py
python3 -B tests/attachments_e2e.py
```

The test scripts accept `--binary PATH`. The design notes describe the search loop and archive format. [Architecture](docs/architecture.md)
