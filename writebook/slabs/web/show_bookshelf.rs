use axum::{
    extract::State,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("web.show_bookshelf")
        .summary("Bookshelf homepage with physical 3D book covers, native <dialog> book creator, first-run prompt, and global search")
        .public()
}

#[derive(sqlx::FromRow)]
struct AccountRow {
    name: String,
}

#[derive(sqlx::FromRow)]
struct BookCard {
    id: String,
    title: String,
    subtitle: String,
    author: String,
    slug: String,
    theme: String,
    cover_blob_id: Option<String>,
    published: bool,
    leaf_count: i64,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    // slabs:allow-scan: accounts is a single-row singleton table
    let account: Option<AccountRow> = sqlx::query_as("SELECT name FROM accounts LIMIT 1")
        .fetch_optional(ctx.db.reader())
        .await?;

    let Some(account) = account else {
        let body = maud! {
            section class="card p-8 sm:p-10 space-y-6 rounded-2xl shadow-sm" {
                header class="space-y-3 text-center" {
                    div class="flex justify-center" {
                        (crate::discovered_slabs::_layout::brand_mark())
                    }
                    p class="text-xs font-semibold uppercase tracking-widest text-muted-foreground" {
                        "Writebook"
                    }
                    h1 class="wb-serif text-3xl font-bold tracking-tight" {
                        "Set up your library"
                    }
                    p class="text-sm text-muted-foreground" {
                        "Initialize your self-hosted Writebook account via "
                        code class="font-mono text-xs" { "POST /api/first_run" }
                        " or create your first author account below."
                    }
                }
                form class="form space-y-4"
                     x-data="{ account_name: '', admin_name: '', admin_email: '', password: '', error: '' }"
                     "@submit.prevent"="fetch('/api/first_run', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ account_name, admin_name, admin_email, password, create_demo_book: true }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json(); error = j.message || 'Setup failed'; } })" {
                    div class="space-y-1.5" {
                        label class="text-xs font-medium text-muted-foreground" { "Library name" }
                        input class="input w-full" name="account_name" x-model="account_name" placeholder="37signals Press" required;
                    }
                    div class="space-y-1.5" {
                        label class="text-xs font-medium text-muted-foreground" { "Admin name" }
                        input class="input w-full" name="admin_name" x-model="admin_name" placeholder="Jason" required;
                    }
                    div class="space-y-1.5" {
                        label class="text-xs font-medium text-muted-foreground" { "Admin email" }
                        input class="input w-full" type="email" name="admin_email" x-model="admin_email" placeholder="admin@example.com" required;
                    }
                    div class="space-y-1.5" {
                        label class="text-xs font-medium text-muted-foreground" { "Password (8+ chars)" }
                        input class="input w-full" type="password" name="password" x-model="password" minlength="8" required;
                    }
                    p class="text-sm text-destructive" x-show="error" x-text="error" x-cloak {}
                    button class="wb-pill wb-pill-primary w-full py-2.5" type="submit" { "Create Library" }
                }
            }
        };
        return Ok(
            crate::discovered_slabs::_layout::setup(&ctx, "First Run · Writebook", body)
                .into_response(),
        );
    };

    let session = ctx.auth.optional_session(&jar).await?;

    let books: Vec<BookCard> = match &session {
        Some(s) if s.role == "admin" => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count
                 FROM books b
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
        Some(s) => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count
                 FROM books b
                 WHERE b.published = 1
                    OR b.everyone_access = 1
                    OR EXISTS (SELECT 1 FROM accesses a WHERE a.book_id = b.id AND a.user_id = ?)
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .bind(&s.user_id)
            .fetch_all(ctx.db.reader())
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published,
                        (SELECT COUNT(*) FROM leaves l WHERE l.book_id = b.id AND l.status = 'active') AS leaf_count
                 FROM books b
                 WHERE b.published = 1
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
    };

    let body = maud! {
        div class="wb-page"
            x-data="{ q: '', hits: [], searched: false }" {
            header class="wb-topbar" {
                div class="mx-auto w-full max-w-6xl flex flex-wrap items-center justify-between gap-4 px-5 sm:px-8 py-3.5" {
                    a href="/" class="flex items-center gap-2.5 text-foreground hover:opacity-85 transition-opacity" {
                        (crate::discovered_slabs::_layout::brand_mark())
                        span class="wb-serif text-lg font-bold tracking-tight" { (account.name) }
                    }

                    form class="flex items-center gap-2 flex-1 min-w-52 max-w-md"
                         action="/api/search"
                         method="get"
                         "@submit.prevent"="if (q.trim()) { fetch('/api/search?q=' + encodeURIComponent(q)).then(r => r.json()).then(d => { hits = d.results || []; searched = true; }); } else { searched = false; hits = []; }" {
                        input class="wb-search-input"
                              type="search"
                              name="q"
                              x-model="q"
                              placeholder="Search books and chapters..."
                              aria-label="Search books";
                        button class="wb-pill wb-pill-sm" type="submit" { "Search" }
                    }

                    nav class="flex items-center gap-2" {
                        @if session.is_some() {
                            button class="wb-pill wb-pill-primary wb-pill-sm"
                                   type="button"
                                   "@click"="document.getElementById('new-book-dialog').showModal()" {
                                "+ New book"
                            }
                            button class="wb-pill wb-pill-sm"
                                   type="button"
                                   "@click"="fetch('/api/session', { method: 'DELETE' }).then(() => window.location.reload())" {
                                "Sign out"
                            }
                        } @else {
                            @if crate::is_demo_mode() {
                                form method="post" action="/web/demo-sign-in" {
                                    button class="wb-pill wb-pill-primary wb-pill-sm" type="submit" {
                                        "Demo account"
                                    }
                                }
                            } @else {
                                button class="wb-pill wb-pill-sm"
                                       type="button"
                                       "@click"="document.getElementById('sign-in-dialog').showModal()" {
                                    "Sign in"
                                }
                            }
                        }
                        @if ctx.config.env.is_dev_or_test() {
                            a class="wb-pill wb-pill-sm" href="/_slabs/manifest" target="_blank" { "Manifest" }
                        }
                    }
                }
            }

            main class="mx-auto w-full max-w-6xl flex-1 px-5 sm:px-8 py-10 sm:py-14 space-y-10" {
                section x-show="searched" x-cloak class="card rounded-2xl p-6 space-y-4 shadow-xs" {
                    div class="flex items-center justify-between border-b border-border pb-3" {
                        div class="flex items-baseline gap-2" {
                            h2 class="text-sm font-semibold tracking-tight" { "Search Results" }
                            span class="text-xs text-muted-foreground" x-text="hits.length + (hits.length === 1 ? ' match' : ' matches')" {}
                        }
                        button type="button" class="wb-pill wb-pill-sm" "@click"="searched = false; hits = []; q = ''" { "Clear" }
                    }
                    template x-if="hits.length === 0" {
                        p class="text-sm text-muted-foreground py-2" { "No matching pages found." }
                    }
                    ul class="divide-y divide-border" {
                        template x-for="hit in hits" ":key"="hit.leaf_id" {
                            li class="py-3 flex flex-col gap-1" {
                                a class="wb-serif text-base font-bold hover:underline"
                                  ":href"="'/b/' + hit.book_id + '/' + hit.book_slug + '/' + hit.leaf_id + '/' + hit.slug"
                                  x-text="hit.title" {}
                                span class="text-xs text-muted-foreground" x-text="hit.book_title + ' — ' + hit.snippet" {}
                            }
                        }
                    }
                }

                div class="flex items-baseline justify-between gap-4 border-b border-border pb-4" {
                    h1 class="wb-serif text-2xl sm:text-3xl font-bold tracking-tight" { "Library" }
                    span class="text-xs font-medium uppercase tracking-widest text-muted-foreground" {
                        (books.len()) (if books.len() == 1 { " book" } else { " books" })
                    }
                }

                @if books.is_empty() && session.is_none() {
                    section class="card rounded-2xl p-12 text-center space-y-3" {
                        h2 class="wb-serif text-xl font-bold" { "Your bookshelf is empty" }
                        p class="text-sm text-muted-foreground max-w-md mx-auto" {
                            "No published books are on the shelf yet. Sign in as an author to create and publish the first book."
                        }
                    }
                } @else {
                    section class="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 gap-6 sm:gap-8" {
                        @for book in &books {
                            @let cover_cls = crate::discovered_slabs::_layout::book_cover_class(&book.theme, &book.slug, &book.id);
                            figure class="flex flex-col gap-2.5" {
                                a href=(format!("/b/{}/{}", book.id, book.slug))
                                  class=(format!("wb-book group {cover_cls}")) {
                                    @if let Some(blob_id) = &book.cover_blob_id {
                                        img src=(format!("/uploads/{blob_id}"))
                                            alt=(book.title)
                                            class="wb-book-cover-img";
                                        div class="wb-book-img-scrim" aria-hidden="true" {}
                                        div class="wb-book-content justify-end" {
                                            div class="space-y-1" {
                                                h2 class="wb-book-title text-lg sm:text-xl line-clamp-3" {
                                                    (book.title)
                                                }
                                                @if !book.author.is_empty() {
                                                    p class="wb-book-author truncate" { (book.author) }
                                                }
                                            }
                                        }
                                    } @else {
                                        div class="wb-book-content" {
                                            div class="space-y-2.5 pt-1" {
                                                @if !book.published {
                                                    span class="inline-block rounded-full border border-white/30 bg-black/20 px-2 py-0.5 text-[10px] font-semibold uppercase tracking-widest text-white/90" {
                                                        "Private"
                                                    }
                                                }
                                                h2 class="wb-book-title text-lg sm:text-xl line-clamp-4" {
                                                    (book.title)
                                                }
                                                @if !book.subtitle.is_empty() {
                                                    p class="wb-book-subtitle line-clamp-3" {
                                                        (book.subtitle)
                                                    }
                                                }
                                            }
                                            div class="wb-book-author truncate" {
                                                @if book.author.is_empty() {
                                                    (account.name)
                                                } @else {
                                                    (book.author)
                                                }
                                            }
                                        }
                                    }
                                }
                                figcaption class="px-1 flex items-center justify-between gap-2 text-xs text-muted-foreground" {
                                    span class="truncate font-medium text-foreground/85" { (book.title) }
                                    span class="shrink-0 tabular-nums" {
                                        (book.leaf_count) (if book.leaf_count == 1 { " page" } else { " pages" })
                                    }
                                }
                            }
                        }

                        @if session.is_some() {
                            div class="flex flex-col gap-2.5" {
                                button type="button"
                                       class="wb-book-ghost"
                                       "@click"="document.getElementById('new-book-dialog').showModal()" {
                                    span class="wb-book-ghost-plus" aria-hidden="true" { "+" }
                                    span class="text-sm font-medium" { "New book" }
                                }
                            }
                        }
                    }
                }
            }

            footer class="border-t border-border mt-12" {
                div class="mx-auto w-full max-w-6xl px-5 sm:px-8 py-6 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" {
                    span { (account.name) " · Published with Writebook" }
                    span { "Simple, distraction-free books on the web" }
                }
            }

            @if session.is_none() {
                dialog id="sign-in-dialog" class="wb-dialog max-w-sm space-y-5" {
                    header class="flex items-center justify-between" {
                        h2 class="wb-serif text-xl font-bold tracking-tight" { "Sign in" }
                        form method="dialog" {
                            button type="submit" class="wb-pill wb-pill-sm" aria-label="Close" { "✕" }
                        }
                    }
                    form id="close-sign-in-dialog" method="dialog" {}
                    form class="form space-y-3.5"
                         x-data="{ email: '', password: '', error: '' }"
                         "@submit.prevent"="fetch('/api/session', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ email, password }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json(); error = j.message || 'Invalid credentials'; } })" {
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Email" }
                            input class="input w-full" type="email" name="email" x-model="email" placeholder="you@example.com" required;
                        }
                        div class="space-y-1" {
                            label class="text-xs font-medium text-muted-foreground" { "Password" }
                            input class="input w-full" type="password" name="password" x-model="password" required;
                        }
                        p class="text-sm text-destructive" x-show="error" x-text="error" x-cloak {}
                        div class="flex justify-end gap-2 pt-2" {
                            button type="submit" form="close-sign-in-dialog" class="wb-pill" { "Cancel" }
                            button type="submit" class="wb-pill wb-pill-primary" { "Sign in" }
                        }
                    }
                }
            }

            dialog id="new-book-dialog" class="wb-dialog max-w-md space-y-5" {
                header class="flex items-center justify-between" {
                    h2 class="wb-serif text-xl font-bold tracking-tight" { "New Book" }
                    form method="dialog" {
                        button type="submit" class="wb-pill wb-pill-sm" aria-label="Close" { "✕" }
                    }
                }
                form id="close-new-book-dialog" method="dialog" {}
                form class="form space-y-3.5"
                     x-data="{ title: '', subtitle: '', author: '', theme: 'blue', published: false, everyone_access: true, error: '' }"
                     "@submit.prevent"="fetch('/api/books', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, subtitle, author, theme, published, everyone_access }) }).then(async r => { if (r.ok) { const b = await r.json(); window.location.href = '/b/' + b.id + '/' + b.slug; } else { const j = await r.json(); error = j.message || 'Could not create book'; } })" {
                    div class="space-y-1" {
                        label class="text-xs font-medium text-muted-foreground" { "Title" }
                        input class="input w-full" name="title" x-model="title" placeholder="Shape Up" required;
                    }
                    div class="space-y-1" {
                        label class="text-xs font-medium text-muted-foreground" { "Subtitle" }
                        input class="input w-full" name="subtitle" x-model="subtitle" placeholder="Stop Running in Circles and Ship Work that Matters";
                    }
                    div class="space-y-1" {
                        label class="text-xs font-medium text-muted-foreground" { "Author" }
                        input class="input w-full" name="author" x-model="author" placeholder="Ryan Singer";
                    }
                    div class="space-y-1" {
                        label class="text-xs font-medium text-muted-foreground" { "Cover Cloth" }
                        select class="select w-full" name="theme" x-model="theme" {
                            option value="blue" { "Navy" }
                            option value="green" { "Forest" }
                            option value="orange" { "Terracotta" }
                            option value="white" { "Ochre" }
                            option value="violet" { "Plum" }
                            option value="black" { "Ink" }
                            option value="magenta" { "Teal" }
                        }
                    }
                    div class="flex flex-wrap items-center gap-4 text-sm pt-1" {
                        label class="flex items-center gap-2 cursor-pointer" {
                            input type="checkbox" x-model="published";
                            span { "Published publicly" }
                        }
                        label class="flex items-center gap-2 cursor-pointer" {
                            input type="checkbox" x-model="everyone_access";
                            span { "Everyone in library" }
                        }
                    }
                    p class="text-sm text-destructive" x-show="error" x-text="error" x-cloak {}
                    div class="flex justify-end gap-2 pt-2" {
                        button type="submit" form="close-new-book-dialog" class="wb-pill" { "Cancel" }
                        button type="submit" class="wb-pill wb-pill-primary" { "Create Book" }
                    }
                }
            }
        }
    };

    let description = format!("Published books and drafts in {}.", account.name);
    Ok(crate::discovered_slabs::_layout::page(
        &ctx,
        &format!("Bookshelf · {}", account.name),
        Some(&description),
        body,
    )
    .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn bookshelf_shows_first_run_before_setup_and_books_after() {
        let app = crate::test_app().await;

        let uninit = app.get("/").await;
        assert_eq!(uninit.status, StatusCode::OK);
        assert!(uninit.text().contains("Set up your library"));

        let setup = app
            .post_json(
                "/api/first_run",
                &json!({
                    "account_name": "Slabs Press",
                    "admin_name": "Ada",
                    "admin_email": "ada@example.com",
                    "password": "password123",
                    "create_demo_book": true
                }),
            )
            .await;
        let cookie = setup.session_cookie().unwrap();

        let shelf = app.get_with_cookie("/", &cookie).await;
        assert_eq!(shelf.status, StatusCode::OK);
        let html = shelf.text();
        assert!(html.contains("Slabs Press"));
        assert!(html.contains("Welcome to Writebook"));
        assert!(html.contains("new-book-dialog"));
    }
}
