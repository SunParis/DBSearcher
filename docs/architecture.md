# Architecture

## Search flow

1. The CLI validates the catalog URL, model configuration and credentials, creates the output directory, and launches a local ChromeDriver session.
2. A planning request translates the original search text into selection criteria and an optional explicit count. The planning prompt receives the start time for relative date expressions.
3. The browser loads the next queued URL, waits for a short pause in DOM updates, and assigns reference numbers to visible elements. Its outline preserves nesting, text, link targets, labels, date attributes and select options.
4. The model receives the original request, the plan, the current outline and any evidence carried from the referring page. It returns matching records, links to explore, an optional immediate browser action, or a reason the search is blocked.
5. The runner archives records, queues newly discovered links, and applies the immediate action. It observes the resulting page again before accepting another action. When a page has no more work, it processes the next queued link.
6. The run finishes when the queue is empty or the requested count is reached. A blocking error reports an incomplete search.

Browser rendering supports search interfaces that update through JavaScript. Its cost is a local browser dependency and a model call for each examined page state. Reference numbers keep actions grounded in observed controls and allow the model to select original HTML. This interaction pattern draws on the structured page snapshots used by Playwright MCP. [Playwright MCP](https://github.com/microsoft/playwright-mcp)

## Components

| Path | Responsibility |
| --- | --- |
| `src/config.rs` | Command-line input and URL validation. |
| `src/model.rs` | Model configuration, HTTP transport, JSON response parsing and retries. |
| `src/agent/` | Planning and page prompts, typed decisions, work queue, loop detection and completion. |
| `src/browser/driver.rs` | Local ChromeDriver process, WebDriver session, command transport and cleanup. |
| `src/browser/*.js` | Fixed scripts for DOM observation, browser actions and record extraction. Rust embeds them in the binary. |
| `src/archive.rs` | Safe title paths, metadata, collision handling and directory publication. |
| `tests/catalog_e2e.py` | HTTP fixtures and output assertions for the complete CLI. |

## Navigation and evidence

Each queued URL carries a short description of the listing evidence that led to it. This lets the detail-page decision use a category or publication date shown only on the listing. Dates are stored as label/value pairs so records can retain multiple date types.

The URL queue deduplicates links. A separate hash of the URL and outline distinguishes JavaScript pagination states that share an address. If a control returns to a known state, the next observation identifies the previous action so the model can try a different control. Repeated ineffective actions become errors. Bounded waits accommodate delayed rendering. The queue and browser session live in memory.

The action protocol accepts page references, search values and option values. An immediate action changes the active page. Queued links are ordinary same-origin URLs that can be opened later in the same browser session. This requires details reached through queued links to have revisit-able URLs. Interfaces that depend on replaying a sequence of modal dialogs can exceed this model.

Credential values are supplied only to the login action. The snapshot omits input values and hidden inputs. Like any other visible page content, account information displayed by a site can appear in the outline.

## Record publication

The browser constructs an inert copy of the observed elements while it builds the outline. It extracts the selected fragments from that copy, so later DOM changes cannot silently substitute different content. Static structural tags, text, HTTP(S) links and time attributes survive. Scripts, event handlers and live form controls are omitted.

The archive hashes the page URL, original title and selected HTML with SHA-256. Under the shared output lock it checks for an existing capture, chooses an available title path, writes both files into a temporary sibling directory, and renames the completed directory into place. The metadata describes the first capture of a given identity. Temporary directories from a forcibly terminated process may remain hidden in the output root. Concurrent writers require a filesystem supporting advisory file locks and same-directory rename.
