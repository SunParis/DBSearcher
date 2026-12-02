# Architecture

## Search loop

`src/agent/mod.rs` builds a search plan from the request and the local start time. Each queued link carries evidence from its listing, such as a category missing from the detail page. The queue deduplicates URLs. A separate hash of the URL and page outline distinguishes responses that share an address, such as consecutive POST results.

For each page, `src/agent/inspect.rs` sends the model the outline, numbered sources, plan and tool history. A decision can select records, queue links, call a tool or report a blocked branch. The loop gives the model a preview of its first proposed archive selection. Invalid references return feedback on the same page. Other queued links can still be processed after the model marks a branch incomplete. The decision format and examples live in the [inspection prompt](../src/agent/inspect.txt).

## Catalog tools

| Tool | Operation |
| --- | --- |
| `read_source` | Read a control or script by reference. Search terms and character offsets select excerpts. The script cache and tool history belong to the active page. |
| `open_json` | Parse a JSON value after an observed source marker and present its records as a new page. |
| `get_data` | Fetch an observed endpoint. The next page receives the feed URL so the model can continue with a returned cursor. |
| `search`, `login` | Submit a form in the catalog session. Hidden defaults and successful controls are encoded in document order. Login requires a same-origin POST. |

`src/catalog/` owns page parsing, forms and the cookie-backed HTTP client. It checks redirect targets before following each hop, including redirects that preserve a POST body. `src/model.rs` uses a separate client for model requests and retries.

## Archive publication

Each selectable element has a range in the page's static HTML buffer. Extracting a parent includes its descendants, so nested selections appear once. JSON objects use the same selection mechanism through an HTML representation of their fields.

`src/archive.rs` hashes the page URL, original title and selected HTML with SHA-256. Under the output directory's `.dbsearcher.lock`, it reuses an identical capture or chooses an available title path. It writes both files to a temporary sibling directory, then renames it into place. Concurrent writers rely on filesystem support for advisory locking and same-directory rename.
