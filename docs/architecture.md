# Architecture

## Search flow

1. The CLI validates the catalog URL, model configuration and credentials, creates the output directory, and creates a catalog HTTP client with a run-local cookie jar.
2. A planning request translates the original search text into selection criteria and an optional explicit count. The planning prompt receives the start time for relative date expressions.
3. The HTTP client loads the next queued URL. The parser assigns reference numbers to HTML elements or to a structured representation of JSON. Its outline preserves nesting, text, link targets, labels, date attributes and select options.
4. The model receives the original request, the plan, the current outline and any evidence carried from the referring page. It returns matching records, links to explore, an optional tool call, or a reason the search is blocked.
5. The runner gives the model an HTML preview of its proposed archive selection. It archives the reviewed records, queues links, and continues with the result of the selected tool. When a page has no more work, it processes the next queued link.
6. The run finishes when the queue is empty or the requested count is reached. A blocking error reports an incomplete search.

The client reads the server response directly. HTML parsing with scripting disabled exposes ordinary links, forms and `noscript` fallbacks. JSON responses and embedded data provide another route to records on sites with dynamic interfaces. If essential data or navigation is available only through script execution, search coverage is limited to the accessible branches.

## Tool decisions

The model selects tools through the JSON decision protocol supported by the configured Chat Completions client. It sees the goal, page outline, numbered source descriptions and results of earlier calls. Source reads preserve the current page and its element references. A form submission, data request or opened JSON value produces a new observation. The model can correct an invalid reference or tool argument using the returned error. Repeating an identical unsuccessful call on the same page marks the branch incomplete.

| Tool | Input and result |
| --- | --- |
| `read_source` | Reads a page-declared control, inline script or same-origin script file by reference. Text search and character offsets allow the model to inspect large bundles incrementally. |
| `open_json` | Parses a source JSON value after a model-selected marker. Element references on the resulting page refer to data from the original source. |
| `get_data` | Requests a source-declared same-origin endpoint using model-selected query parameters. The resulting page carries the feed URL forward so subsequent calls can use response-provided cursors. |
| `search`, `login` | Submit an observed HTML form using the existing catalog session. |

## Components

| Path | Responsibility |
| --- | --- |
| `src/config.rs` | Command-line input and URL validation. |
| `src/model.rs` | Model configuration, HTTP transport, JSON response parsing and retries. |
| `src/agent/` | Planning and page prompts, typed decisions, work queue, loop detection and completion. |
| `src/catalog/mod.rs` | Catalog HTTP transport, redirects, cookies, proxy settings and response formats. |
| `src/catalog/tools.rs` | Page-declared sources, cached script reads, JSON decoding and data URL construction. |
| `src/catalog/forms.rs` | Form ownership, submitted fields, login credentials and URL-encoded requests. |
| `src/catalog/page.rs` | HTML parsing, stable references and static record fragments. |
| `src/catalog/structured.rs` | JSON representation with addressable records and source-provided links. |
| `src/archive.rs` | Safe title paths, metadata, collision handling and directory publication. |
| `tests/catalog_e2e.py` | HTTP fixtures and output assertions for the complete CLI. |

## Navigation and evidence

Each queued URL carries a short description of the listing evidence that led to it. This lets the detail-page decision use a category or publication date shown only on the listing. Dates are stored as label/value pairs so records can retain multiple date types.

The URL queue deduplicates links. A separate hash of the URL and outline distinguishes server responses that share an address, such as successive POST results. A repeated response lets the model choose a different form action. The queue and cookies live in memory. Redirect targets are checked before following each hop, including redirects that preserve a POST body.

The action protocol accepts observed form references, search values and option values. The client includes successful controls and hidden defaults in document order, validates credential fields and submits login only through a same-origin POST form. The outline omits hidden inputs and password values. Account information displayed by a site can appear in the outline.

## Record publication

The parser builds a static HTML buffer alongside the outline. Each selectable element has a range in that buffer. Extraction uses those ranges to preserve original text, headings, lists and tables while removing nested duplicates. JSON objects use labeled fields in static HTML. Scripts and event handlers are omitted.

The archive hashes the page URL, original title and selected HTML with SHA-256. Under the shared output lock it checks for an existing capture, chooses an available title path, writes both files into a temporary sibling directory, and renames the completed directory into place. The metadata describes the first capture of a given identity. Temporary directories from a forcibly terminated process may remain hidden in the output root. Concurrent writers require a filesystem supporting advisory file locks and same-directory rename.
