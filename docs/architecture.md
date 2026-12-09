# Architecture

## Search loop

`src/agent/mod.rs` builds a search plan from the request and the local start time. Each queued link carries its listing's access mode (HTTP or browser) and evidence such as a category missing from the detail page. The queue deduplicates URLs including their fragments, so browser routes such as `#/one` and `#/two` remain distinct. The loop identifies an observation by access mode, URL and a hash of the outline. This lets it inspect different results at the same URL, including consecutive POST responses.

For each page, `src/agent/inspect.rs` sends the model the outline, numbered sources, plan and tool history. A decision can select records, queue links, call a tool or report a blocked branch. The prompt asks the model to finish the current observation when its content and links suffice, reserving rendering for a missing result or control that requires JavaScript. The loop gives the model a preview of its first proposed archive selection. Invalid references return feedback on the same page. Other queued links can still be processed after the model marks a branch incomplete. [Inspection prompt](../src/agent/inspect.txt)

## Catalog tools

| Page | Tool | Operation |
| --- | --- | --- |
| HTTP | `search` | Submit a form with hidden defaults and successful controls in document order. |
| HTTP | `read_source` | Read a numbered script, control's attributes or OpenSearch description. Search terms and character offsets select excerpts. The cache and tool history belong to the active observation. |
| HTTP | `open_json` | Parse an object or array following an observed source marker and expose its records as a page. |
| HTTP | `get_data` | Fetch a declared endpoint. The next page receives the feed URL for cursor pagination. |
| HTTP | `render` | Open the current URL in Chromium when rendering is available. |
| Browser | `observe`, `click`, `fill`, `scroll`, `back` | Inspect the tab, act on observed controls or revisit the previous page. |
| Either | `login` | Supply configured credentials to the selected same-origin POST form. |

`src/catalog/` owns page parsing, forms and the cookie-backed HTTP client. It checks redirect targets before following each hop, including redirects that preserve a POST body. `src/model.rs` uses a separate client for model requests and retries.

At startup the catalog checks whether the configured Chromium executable is available before offering `render` to the model. Chromium starts on demand and uses the Chrome DevTools Protocol on loopback with a temporary profile. An isolated world maps each rendered observation to its live DOM nodes. The catalog imports cookies after each successful browser observation. If an intervening HTTP branch changes or deletes cookies, the catalog applies those changes when it resumes the tab, preserving its browser storage and history.

A browser failure retires the session and retries the current URL with an HTTP GET and the last synchronized cookies. That URL stays on HTTP for the run. Other URLs can start a fresh session unless the Chromium executable is missing or lacks execute permission. An HTTP fallback that selects no records or links needs a quote from the listing to complete the branch.

When recovery or a data request returns the same URL and HTTP document, inspection continues with the previous tool history and cached sources. A source search miss returns an excerpt starting at the requested offset. A duplicate call gives the model a chance to choose a different operation. Across observations, the loop tracks the operation and its starting and ending states to distinguish backtracking from a cycle.

## Archive publication

Each selectable element has a range in the page's static HTML buffer. Extracting a parent includes its descendants, so nested selections appear once. JSON objects use the same selection mechanism through an HTML representation of their fields.

`src/archive.rs` hashes the page URL, original title and selected HTML with SHA-256. Under the output directory's `.dbsearcher.lock`, it reuses an identical capture or chooses an available title path. It writes both files to a temporary sibling directory, then renames it into place. Concurrent writers rely on filesystem support for advisory locking and same-directory rename.

With full-page capture enabled, SingleFile reopens the observation URL once for all records selected together that still need a snapshot. It runs after their standard archives are on disk. DBSearcher verifies each record's selected text against the captured page, then publishes the HTML via a temporary file in that record's directory. Concurrent or later runs can add a missing snapshot while preserving an existing one.

With attachment expansion enabled, the model receives each saved `content.html` and its numbered anchors in a separate review. Its `attachment_links` decision selects files from that record. The search loop removes those URLs from its navigation queue to avoid revisiting a downloaded file as a catalog page. The downloader performs HTTP GETs with the configured proxy and cookie store and can follow redirects between file hosts. It stages each file under `attachments/` before publishing it. A later run can retry missing files and reuse completed ones. [Attachment review prompt](../src/archive/attachments.txt)
