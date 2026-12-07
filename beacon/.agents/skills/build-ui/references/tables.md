# Responsive data tables

Keep tabular data in a real table. On narrow screens, allow the table region to scroll
without making the entire page overflow. Do not change rows/cells to `display: block`
or hide columns containing essential information merely to fit a phone.

## Maud rendering helper

```rust
use slabs::prelude::*;

fn projects_table(rows: &[(i64, String, String)]) -> Markup {
    maud! {
        section aria-labelledby="projects-heading" {
            h2 id="projects-heading" { "Projects" }
            p id="projects-scroll-hint" { "On small screens, scroll the table sideways to see all columns." }
            div class="table-scroll" tabindex="0" role="region"
                aria-labelledby="projects-heading" aria-describedby="projects-scroll-hint" {
                table {
                    caption { "Projects and their current status" }
                    thead {
                        tr {
                            th scope="col" { "Project" }
                            th scope="col" { "Status" }
                            th scope="col" { "Actions" }
                        }
                    }
                    tbody {
                        @for (id, name, status) in rows {
                            tr {
                                th scope="row" { (name) }
                                td { (status) }
                                td {
                                    a href=(format!("/projects/{id}")) {
                                        "View " span class="sr-only" { (name) }
                                    }
                                }
                            }
                        }
                        @if rows.is_empty() {
                            tr { td colspan="3" { "No projects yet." } }
                        }
                    }
                }
            }
        }
    }
}
```

Use stable row IDs if morphing rows. Keep interactive controls out of automatically
replaced cells while a user edits them. A loading state should preserve the table's
space rather than briefly collapsing the page.

## Authored CSS

```css
.table-scroll { max-inline-size: 100%; overflow-x: auto; }
.table-scroll:focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }
.table-scroll table { border-collapse: collapse; inline-size: 100%; }
.table-scroll th, .table-scroll td { padding: 0.75rem; text-align: start; vertical-align: top; }
.table-scroll th[scope="row"] { overflow-wrap: anywhere; }
.sr-only {
  position: absolute; inline-size: 1px; block-size: 1px; padding: 0;
  margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; border: 0;
}
```

If the page puts this region inside a grid/flex child, give that child `min-inline-size: 0`
so its intrinsic table width cannot force the page wider. Use logical CSS properties so
RTL content retains sensible alignment. Avoid a fixed table minimum width unless the
data actually requires it.

## Sorting and pagination

Use ordinary links such as `/projects?sort=name&direction=asc&page=2`, optionally enhanced
with `hx-get` targeting the table region. The server owns ordering and pagination. Bind
filter values; map sort keys to a small allowlist of literal SQL orderings rather than
interpolating request strings. Put `aria-sort="ascending"` or `"descending"` only on the
currently sorted header. Announce the new ordering once in a separate persistent status
region and preserve focus on the corresponding sort control after a swap.

For long tables, use server pagination before adding virtualization or
`content-visibility`; retain browser find and assistive-technology access to visible rows.

## Verify

- Header and row relationships are meaningful with a screen reader; repeated action
  links have distinct names. Empty and long unbroken text states remain readable.
- At 320 CSS pixels and enlarged text, only the table region scrolls horizontally.
  Keyboard users can focus and scroll that region without getting trapped.
- Sorting and pagination work with JavaScript disabled and through HTMX. Focus remains
  on a useful control after replacement and query parameters survive refresh/back.
- User-controlled sort/filter parameters cannot become SQL syntax.

Sources: [WAI tables tutorial](https://www.w3.org/WAI/tutorials/tables/),
[Modern Web Guidance](https://github.com/GoogleChrome/modern-web-guidance).
