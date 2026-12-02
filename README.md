# DBSearcher

DBSearcher searches a web catalog from a natural-language request and saves each matching entry in its own directory. A language model interprets the request and the catalog's rendered pages. Chromium follows links, operates search controls and reads the selected record content.

## Run a search

DBSearcher runs from an SSH shell on a headless Linux server. It starts Chromium in headless mode for every search, including sites that use JavaScript. The browser renders pages in memory without a desktop session, X server or Xvfb.

Install Chromium or Chrome and its matching `chromedriver` on the server. On Debian, APT provides matching packages.

```sh
sudo apt-get update
sudo apt-get install --no-install-recommends chromium chromium-driver chromium-sandbox
```

Run searches as a regular user with write access to the temporary and output directories. Rust and Cargo are build dependencies. You can also copy the release executable from a compatible Linux build host. Development and browser tests used Rust 1.99.1 and Chromium/ChromeDriver 158 on Linux.

```sh
cargo build --release --locked
./target/release/dbsearcher \
  --llm-config ./llm.toml \
  --url https://books.toscrape.com/ \
  --query "Find the Travel book titled It's Only the Himalayas and save its description and product information." \
  --output ./books
```

Create the model configuration using the following format. The repository ignores the root-level `llm.toml`. A template is available in [examples/llm.toml](examples/llm.toml).

```toml
[llm]
url = "https://api.openai.com/v1"
api-key = "your-api-key"
model-name = "your-model-name"
effort = "medium"
```

The model service must support OpenAI-compatible Chat Completions, the configured `reasoning_effort` value, and text responses containing JSON. A bare host uses `/v1/chat/completions`. A base path such as `/api/v1` gains `/chat/completions`. A full Chat Completions endpoint is also accepted.

| Input | Meaning |
| --- | --- |
| `--llm-config FILE` | Required. Path to the TOML file. |
| `--url URL` | Required. Canonical HTTP or HTTPS address of the catalog. Start at a listing, a search form or a detail page. |
| `--query TEXT` | Required. Describe the categories, dates and other conditions in your language. Specify which date matters if the catalog has several. |
| `--output DIR` | Required. DBSearcher creates this directory and any missing parents. |
| `--proxy URL` | Optional. Browser proxy such as `http://127.0.0.1:7890`. HTTP, HTTPS and SOCKS5 proxy URLs without credentials are accepted. The model client uses its own network settings. |
| `--username`, `--password` | Optional pair. Also available as `DBSEARCHER_USERNAME` and `DBSEARCHER_PASSWORD`. Environment variables keep credentials out of the command line. |

Relative dates use the start time and local UTC offset of the search. A request can specify its own time zone. If the user asks for a maximum number of records, the agent can stop once it reaches that count. For ranked results it depends on the ordering exposed by the site.

## Read the results

```text
books/
  It's Only the Himalayas/
    content.html
    metadata.json
```

Open `content.html` for the selected text, headings, links and tables captured from the rendered page. The archive uses static HTML. External images, stylesheets, downloads and scripts are omitted. Each `metadata.json` records the original title, page URL, categories, labeled timestamps, the model's explanation of the match, and a content identifier.

Titles retain Unicode. Characters unsuitable for filenames are replaced, and collisions receive a suffix. An identical capture reuses the existing directory. Changed content can produce a second version. Existing results in the output directory remain available across searches. A hidden `.dbsearcher.lock` coordinates simultaneous writers.

The CLI prints each matched directory and ends with the record and page counts. A completed search with zero matches exits successfully. A connection failure, unsupported interaction or blocked branch exits with an error. Entries already published remain readable.

## Site and model behavior

The browser supports conventional links, searchable forms, selects, checkboxes, JavaScript buttons, inline entries, detail pages and pagination in the main document. It keeps a fresh session and cookies for each run. Form login supports same-origin POST forms with a username field, password field and submit control. Sites requiring cross-origin single sign-on, MFA, CAPTCHA, native HTTP authentication, iframe interaction or download-only records are outside this version's coverage.

The configured model receives the request, page addresses, visible text, form descriptions and link targets, including content displayed after login. The login operation supplies credentials directly to the browser. DBSearcher sends the full page outline and sets no request-level output token cap. The provider's context window still applies. Catalog coverage and match decisions depend on what the model recognizes on each page.

Each model request gets an initial attempt and up to **10 additional retries** for transport failures, incomplete response transfers, HTTP 408, 429 or 5xx responses. The delay grows from one to sixteen seconds. A numeric `Retry-After` header takes precedence. Configuration errors and invalid response JSON surface immediately.

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/catalog_e2e.py
```

The end-to-end test runs local catalog and model fixtures over HTTP with a real browser. It exercises ten failed model calls, password login, a category filter, JavaScript pagination on an unchanged URL, detail pages and two different date fields. It checks the exact set of saved records and reads their archived files. To exercise the same catalog against a real service, run `python3 tests/catalog_e2e.py --llm-config ./llm.toml`. Use `--binary PATH` if the executable is outside `target/debug`.

The design notes cover traversal, archive identity and module responsibilities. [Architecture](docs/architecture.md)
