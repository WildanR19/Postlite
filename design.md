# Design — Postlite desktop

The desktop app is a workbench for sending and inspecting API requests. Its visual system carries the website's warm paper, graphite, and ember into a compact native interface.

## Workbench

- Put the workspace and its active environment beside the Postlite mark. Keep global actions at the opposite edge.
- Show collections, environments, and history in the shared rail and resizable sidebar. Mark the selected request in both the collection tree and tab strip.
- Keep one address bar above the request and response panes. Method, URL, and Send form the main workflow. Save and the layout control sit to their right.
- Stack panels by default. At 840 px of usable workbench width, offer a side-by-side view. When space shrinks, use the stacked layout and restore the user's choice when space returns. Save the two separator sizes independently.
- Give each pane a clear heading and move Cookies and Code into the request header. Keep response status, time, and size together before response actions.
- Use the empty workspace to help someone open, create, or import a request. Use a quiet icon and keyboard hint for a response that has yet to arrive.

## Palette

Three materials carry the interface: a graphite chassis (top bar, rail, sidebar, tab strip), warm paper for the request, and a recessed well for the response. Depth comes from a 1px top highlight on each plate and from the surface ladder, not from drop shadows.

The default accent is ember. The eight accent presets change action and focus colors. Request methods, response statuses, and syntax retain consistent semantic colors.

| Token | Dark | Light |
| --- | --- | --- |
| `--bg-0` response well, rail, status bar | `#141110` | `#eee4d5` |
| `--bg-1` request paper | `#26211b` | `#fffdf8` |
| `--bg-2` raised controls | `#2c2621` | `#f7f0e4` |
| `--bg-3` hover | `#383029` | `#ece2d2` |
| `--bg-side` chassis | `#1b1815` | `#f4ecdf` |
| `--line` | `#3d342c` | `#d5c6b1` |
| `--fg` | `#f8eee2` | `#241a14` |
| `--accent` ember | `#ff8964` | `#ae3218` |

`ui/styles.css` owns the tokens. Theme, accent, and workbench style use `data-theme`, `data-accent`, and `data-appearance` on the root element.

## Appearances

The Workbench style setting is independent of light and dark mode and the accent. The app remembers it with the other preferences and applies it without switching the active request or response view.

| Style | Structure |
| --- | --- |
| Workbench | Warm surfaces, balanced spacing, and the original workbench controls |
| Classic | Cool graphite surfaces, compact chrome, outlined controls, and the original request/response styling |
| Focus | Low-contrast surfaces, generous spacing, and restrained accent color |
| Terminal | Compact chrome, monospace labels, square controls, and striped parameter rows |
| Studio | Rounded panes and controls, pill-shaped tabs, and larger headings with more space |
| Ledger | Serif headings, divided request tabs, ruled navigation rows, and a response gutter |

## Type and movement

- Set the wordmark, pane labels, table headings, and numerals in Bahnschrift, a DIN-derived grotesque that reads as an instrument face. Body text stays in Segoe UI Variable; URLs, code, methods, and metrics use Cascadia Code. Both fall back gracefully where they are absent.
- Verbs in the tree and tab strip are colored mono text with a 3px hue tick. The filled method block is reserved for the address bar, so the active request carries the loud version and the list stays quiet.
- Use weight, surface contrast, and short rules for hierarchy. The Send button has a solid accent fill in Workbench, outlined accent in Classic, and a quiet neutral fill with an accent outline in Focus. The selected tab and focused controls use the active accent.
- Keep the shell flat. Use shadows on the floating popovers and drawers. The empty workspace and the idle response fade their dot grid out at the edges.
- Keep hover and pane transitions at 140 ms and 200 ms. Respect the system reduced-motion preference and expose both resize handles to keyboard users.
