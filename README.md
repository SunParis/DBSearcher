# DBSearcher

DBSearcher searches a web catalog from a natural-language request and saves each matching entry in its own directory. A language model interprets the request and the source data. A Rust HTTP client follows links, submits forms and keeps the catalog session.

## Run a search

Build with Rust and Cargo, then run the executable on a compatible Linux server with system CA certificates and write access to the output directory. All catalog parsing runs inside the executable. No browser, driver or desktop installation is required.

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
| `--url URL` | Required. Canonical HTTP or HTTPS address of the catalog. Start at a listing, a search form, a detail page or a JSON endpoint. |
| `--query TEXT` | Required. Describe the categories, dates and other conditions in your language. Specify which date matters if the catalog has several. |
| `--output DIR` | Required. DBSearcher creates this directory and any missing parents. |
| `--proxy URL` | Optional. Catalog HTTP client proxy such as `http://127.0.0.1:7890`. HTTP, HTTPS and SOCKS5 proxy URLs without credentials are accepted. The model client uses its own network settings. |
| `--username`, `--password` | Optional pair. Also available as `DBSEARCHER_USERNAME` and `DBSEARCHER_PASSWORD`. Environment variables keep credentials out of the command line. |

Relative dates use the start time and local UTC offset of the search. A request can specify its own time zone. If the user asks for a maximum number of records, the agent can stop once it reaches that count. For ranked results it depends on the ordering exposed by the site.

## Read the results

```text
books/
  It's Only the Himalayas/
    content.html
    metadata.json
```

Open `content.html` for the selected text, headings, links and tables captured from HTML or a structured HTML representation of JSON. The archive uses static HTML. External images, stylesheets, downloads and scripts are omitted. Each `metadata.json` records the original title, page URL, categories, labeled timestamps, the model's explanation of the match, and a content identifier.

Titles retain Unicode. Characters unsuitable for filenames are replaced, and collisions receive a suffix. An identical capture reuses the existing directory. Changed content can produce a second version. Existing results in the output directory remain available across searches. A hidden `.dbsearcher.lock` coordinates simultaneous writers.

The CLI prints each matched directory and ends with the record and page counts. A completed search with zero matches exits successfully. A connection failure, unsupported interaction or blocked branch exits with an error. Entries already published remain readable.

## Site and model behavior

The HTTP client follows same-origin links and submits GET or URL-encoded POST forms. It supports search fields, select controls, checkboxes, radio buttons, hidden form tokens, cookies and same-origin form login. A script-driven catalog can also expose records in embedded JSON or JSON-LD, through a linked JSON feed, or through a JSON URL you supply directly.

For a script-driven control such as “Load more”, the model can read its attributes, inspect inline or linked same-origin scripts, and request an observed data endpoint with the catalog session. The next response becomes a new observation. The model can use its continuation cursor or decide that the listing has ended. It can also open a JSON literal inside a script as a page of selectable records. Before archiving the first proposed selection on a page, the runner shows the model the HTML it selected so it can correct missing or unrelated content.

These tools read source and issue GET data requests. Sites that require executing arbitrary JavaScript, a custom POST API, cross-origin single sign-on, MFA or CAPTCHA can exceed their coverage. A recognized obstacle produces an incomplete search and an error exit. A hidden route can escape detection.

The configured model receives the request, page addresses, the extracted text, structured data, requested script excerpts, form descriptions and link targets, including content available after login. The HTTP client fills the supplied credentials during the login request. DBSearcher sends the full page outline and sets no request-level output token cap. The provider's context window still applies. Catalog coverage and match decisions depend on what the model recognizes on each page.

Each model request gets an initial attempt and up to **10 additional retries** for transport failures, incomplete response transfers, HTTP 408, 429 or 5xx responses. The delay grows from one to sixteen seconds. A numeric `Retry-After` header takes precedence. Configuration errors surface immediately. A malformed model decision receives validation feedback so the model can correct its response.

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/catalog_e2e.py
```

The end-to-end test runs local catalog and model fixtures with an executable search path containing no external tools. It exercises ten failed model calls, password login with a hidden form token, a category filter, HTML-to-JSON pagination, script-only obstacles, detail pages and two different date fields. It checks the exact set of saved records and reads their archived files. To exercise the same catalog against a real service, run `python3 tests/catalog_e2e.py --llm-config ./llm.toml`. Use `--binary PATH` if the executable is outside `target/debug`.

The live-model scenario suite gives each run fresh catalog servers and verifies the exact records, dates, and field notes saved. Its cursor fixture generates new endpoint names, parameter names and cursor values. Other cases cover inline records, headings separated from their body, embedded data, a linked script, duplicate links, an empty catalog and an unavailable second page.

```sh
cargo build --release --locked
python3 tests/agent_cases.py --llm-config ./llm.toml
```

The design notes cover traversal, archive identity and module responsibilities. [Architecture](docs/architecture.md)
