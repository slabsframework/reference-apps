use axum::{
    extract::State,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("web.show_bookshelf")
        .summary("Bookshelf homepage with vibrant OKLCH covers, native <dialog> book creator, first-run setup panel, and global search")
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
    author: String,
    slug: String,
    theme: String,
    cover_blob_id: Option<String>,
    published: bool,
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    use crate::discovered_slabs::{_icons as icons, _layout as layout};

    // slabs:allow-scan: accounts is a single-row singleton table
    let account: Option<AccountRow> = sqlx::query_as("SELECT name FROM accounts LIMIT 1")
        .fetch_optional(ctx.db.reader())
        .await?;

    let Some(account) = account else {
        let body = maud! {
            section class="wb-panel wb-shadow flex flex-col gap-5 text-center" {
                header class="flex flex-col items-center gap-3" {
                    (layout::brand_mark())
                    h1 class="text-2xl font-extrabold tracking-tight leading-tight m-0" {
                        "Set up your library"
                    }
                    p class="text-sm text-muted-foreground m-0" {
                        "Initialize your self-hosted Writebook via "
                        code class="font-mono text-xs" { "POST /api/first_run" }
                        " or create your admin account below."
                    }
                }
                form class="flex flex-col gap-3.5 text-left"
                     action=(crate::routes::setup::first_run())
                     method="post"
                     x-data="{ account_name: '', admin_name: '', admin_email: '', password: '', error: '' }"
                     "@submit.prevent"="error = ''; fetch($el.action, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ account_name, admin_name, admin_email, password, create_demo_book: true }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; error = firstField || j.message || 'Setup failed'; } }).catch(() => { error = 'Setup failed. Check your connection and try again.'; })" {
                    label class="wb-input-actor" {
                        input class="wb-input" name="account_name" x-model="account_name" placeholder="Library name (e.g. 37signals Press)" required autofocus;
                        (icons::books())
                    }
                    label class="wb-input-actor" {
                        input class="wb-input" name="admin_name" x-model="admin_name" placeholder="Your name" autocomplete="name" required;
                        (icons::person())
                    }
                    label class="wb-input-actor" {
                        input class="wb-input" type="email" name="admin_email" x-model="admin_email" placeholder="Email address" autocomplete="username" required;
                        (icons::email())
                    }
                    label class="wb-input-actor" {
                        input class="wb-input" type="password" name="password" x-model="password" placeholder="Password (8+ chars)" autocomplete="new-password" minlength="8" required;
                        (icons::password())
                    }
                    p class="text-sm text-destructive text-center m-0" x-show="error" x-text="error" x-cloak {}
                    div class="flex justify-center pt-2" {
                        button class="wb-btn wb-btn-circle wb-btn-reversed" type="submit" aria-label="Create library" {
                            (icons::arrow_right())
                            span class="wb-sr-only" { "Create Library" }
                        }
                    }
                }
            }
        };
        return Ok(layout::setup(&ctx, "Set up Writebook", body).into_response());
    };

    let (jar, flash) = htmx::take_flash(&ctx.auth, jar);
    let session = ctx.auth.optional_session(&jar).await?;

    let books: Vec<BookCard> = match &session {
        Some(s) if s.role == "admin" => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published
                 FROM books b
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
        Some(s) => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published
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
                "SELECT b.id, b.title, b.author, b.slug, b.theme, b.cover_blob_id,
                        (b.published != 0) AS published
                 FROM books b
                 WHERE b.published = 1
                 ORDER BY b.updated_at DESC, b.id DESC",
            )
            .fetch_all(ctx.db.reader())
            .await?
        }
    };

    let themes: &[(&str, &str, &str)] = &[
        ("blue", "Blue", "wb-swatch-blue"),
        ("orange", "Orange", "wb-swatch-orange"),
        ("magenta", "Magenta", "wb-swatch-magenta"),
        ("green", "Green", "wb-swatch-green"),
        ("violet", "Violet", "wb-swatch-violet"),
        ("white", "White", "wb-swatch-white"),
        ("black", "Black", "wb-swatch-black"),
    ];

    let can_create_book = session.is_some() && !crate::is_demo_mode();

    let body = maud! {
        div class="wb-page"
            x-data="{ q: '', hits: [], searched: false }" {
            header class="wb-header" {
                nav class="wb-header-nav" {
                    button type="button"
                           class="wb-btn wb-btn-circle"
                           aria-label="Search library"
                           title="Search library"
                           "@click"="document.getElementById('search-dialog').showModal()" {
                        (icons::search())
                        span class="wb-sr-only" { "Search" }
                    }

                    a href=(crate::routes::web::show_bookshelf()) class="wb-wordmark" {
                        (layout::brand_mark())
                        span { (account.name) }
                    }

                    div class="flex items-center gap-2" {
                        @if session.is_some() {
                            button type="button"
                                   class="wb-btn wb-btn-circle"
                                   aria-label="Sign out"
                                   title="Sign out"
                                   data-sign-out-url=(crate::routes::auth::sign_out())
                                   "@click"="fetch($el.dataset.signOutUrl, { method: 'DELETE' }).then(() => window.location.reload()).catch(() => window.location.reload())" {
                                (icons::logout())
                                span class="wb-sr-only" { "Sign out" }
                            }
                        } @else {
                            @if crate::is_demo_mode() {
                                form method="post" action=(crate::routes::auth::demo_sign_in()) {
                                    button class="wb-btn wb-btn-reversed wb-btn-small" type="submit" {
                                        "Demo account"
                                    }
                                }
                            } @else {
                                button type="button"
                                       class="wb-btn wb-btn-circle"
                                       aria-label="Sign in"
                                       title="Sign in"
                                       "@click"="document.getElementById('sign-in-dialog').showModal()" {
                                    (icons::login_keys())
                                    span class="wb-sr-only" { "Sign in" }
                                }
                            }
                        }
                    }
                }
            }

            main class="flex-1 w-full" {
                @if books.is_empty() && session.is_none() {
                    section class="mx-auto max-w-md px-6 py-20 text-center space-y-3" {
                        h1 class="text-2xl font-extrabold tracking-tight" { "Your library is empty" }
                        p class="text-sm text-muted-foreground" {
                            "No published books are on the shelf yet. Sign in to create and publish the first book."
                        }
                    }
                } @else {
                    div class="wb-library" {
                        @for book in &books {
                            @let theme_cls = layout::book_theme_class(&book.theme, &book.slug, &book.id);
                            figure class="wb-library-book" {
                                a href=(crate::routes::web::show_book_page(&book.id, &book.slug))
                                  class=(format!("wb-cover {theme_cls}")) {
                                    @if let Some(blob_id) = &book.cover_blob_id {
                                        img src=(crate::routes::uploads::serve_blob(blob_id))
                                            alt=(format!("Cover for {}", book.title))
                                            class="wb-cover-img";
                                    } @else {
                                        span class="wb-cover-title" aria-hidden="true" {
                                            (book.title)
                                        }
                                    }
                                    @if !book.published {
                                        span class="wb-cover-badge" {
                                            (icons::lock())
                                            span { "Private" }
                                        }
                                    }
                                }
                                figcaption class="wb-library-meta" {
                                    strong { (book.title) }
                                    @if !book.author.is_empty() {
                                        span { (book.author) }
                                    }
                                }
                            }
                        }

                        @if can_create_book {
                            figure class="wb-library-book" {
                                button type="button"
                                       class="wb-library-empty"
                                       aria-label="Create a new book"
                                       "@click"="document.getElementById('new-book-dialog').showModal()" {
                                    span class="wb-btn wb-btn-circle wb-btn-positive" aria-hidden="true" {
                                        (icons::add())
                                    }
                                }
                                figcaption class="wb-library-meta" {
                                    span { "New book" }
                                }
                            }
                        }
                    }
                }
            }

            footer class="py-8 text-center text-xs text-muted-foreground" {
                span { (account.name) " · Built with Writebook" }
                @if ctx.config.env.is_dev_or_test() {
                    " · "
                    a class="underline hover:text-foreground" href="/_slabs/manifest" target="_blank" {
                        "Manifest"
                    }
                }
            }

            dialog id="search-dialog" class="wb-dialog wb-shadow" {
                div class="flex flex-col gap-4" {
                    div class="flex items-center justify-between gap-3" {
                        h2 class="text-lg font-extrabold tracking-tight m-0" { "Search library" }
                        form method="dialog" {
                            button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                (icons::remove())
                            }
                        }
                    }
                    form class="flex items-center gap-2"
                         action=(crate::routes::search::search_books())
                         method="get"
                         "@submit.prevent"="if (q.trim()) { fetch($el.action + '?q=' + encodeURIComponent(q)).then(r => { if (!r.ok) throw new Error('Search failed'); return r.json(); }).then(d => { hits = d.results || []; searched = true; }).catch(() => { hits = []; searched = true; }); } else { searched = false; hits = []; }" {
                        label class="wb-input-actor flex-1" {
                            input class="wb-input"
                                  type="search"
                                  name="q"
                                  x-model="q"
                                  placeholder="Search books and pages..."
                                  aria-label="Search books";
                            (icons::search())
                        }
                        button class="wb-btn wb-btn-reversed" type="submit" { "Search" }
                    }
                    div x-show="searched" x-cloak class="flex flex-col gap-1 max-h-80 overflow-y-auto" {
                        template x-if="hits.length === 0" {
                            p class="text-sm text-muted-foreground py-2 text-center" {
                                "No matching pages found."
                            }
                        }
                        template x-for="hit in hits" ":key"="hit.leaf_id" {
                            a class="wb-search-result"
                              ":href"="'/b/' + hit.book_id + '/' + hit.book_slug + '/' + hit.leaf_id + '/' + hit.slug" {
                                strong class="text-sm font-bold" x-text="hit.title" {}
                                span class="text-xs text-muted-foreground" x-text="hit.snippet ? (hit.book_title + ' · ' + hit.snippet) : hit.book_title" {}
                            }
                        }
                    }
                }
            }

            @if session.is_none() {
                dialog id="sign-in-dialog" class="wb-dialog wb-shadow" {
                    div class="flex flex-col gap-5 text-center" {
                        form method="dialog" {
                            button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-panel-close" aria-label="Close" {
                                (icons::remove())
                            }
                        }
                        div class="flex flex-col items-center gap-2" {
                            (layout::brand_mark())
                            h2 class="text-2xl font-extrabold tracking-tight m-0" { "Sign in" }
                        }
                        form class="flex flex-col gap-3.5 text-left"
                             data-sign-in-url=(crate::routes::auth::sign_in())
                             x-data="{ email: '', password: '', error: '' }"
                             "@submit.prevent"="error = ''; fetch($el.dataset.signInUrl, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ email, password }) }).then(async r => { if (r.ok) { window.location.reload(); } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; error = firstField || j.message || 'Invalid credentials'; } }).catch(() => { error = 'Sign in failed. Check your connection and try again.'; })" {
                            label class="wb-input-actor" {
                                input class="wb-input" type="email" name="email" x-model="email" placeholder="Enter your email address" autocomplete="username" required;
                                (icons::email())
                            }
                            label class="wb-input-actor" {
                                input class="wb-input" type="password" name="password" x-model="password" placeholder="Enter your password" autocomplete="current-password" required;
                                (icons::password())
                            }
                            p class="text-sm text-destructive text-center m-0" x-show="error" x-text="error" x-cloak {}
                            div class="flex justify-center pt-1" {
                                button type="submit" class="wb-btn wb-btn-circle wb-btn-reversed" aria-label="Sign in" {
                                    (icons::arrow_right())
                                    span class="wb-sr-only" { "Sign in" }
                                }
                            }
                        }
                    }
                }
            }

            @if can_create_book {
                dialog id="new-book-dialog" class="wb-dialog wb-shadow" {
                    div class="flex flex-col gap-5" {
                        header class="flex items-center justify-between" {
                            h2 class="text-xl font-extrabold tracking-tight m-0" { "New Book" }
                            form method="dialog" {
                                button type="submit" class="wb-btn wb-btn-circle wb-btn-small wb-btn-borderless" aria-label="Close" {
                                    (icons::remove())
                                }
                            }
                        }
                        form id="close-new-book-dialog" method="dialog" {}
                        form class="flex flex-col gap-3.5"
                             data-create-book-url=(crate::routes::books::create_book())
                             x-data="{ title: '', subtitle: '', author: '', theme: 'blue', published: false, everyone_access: true, error: '' }"
                             "@submit.prevent"="error = ''; fetch($el.dataset.createBookUrl, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title, subtitle, author, theme, published, everyone_access }) }).then(async r => { if (r.ok) { const b = await r.json(); window.location.href = '/b/' + b.id + '/' + b.slug; } else { const j = await r.json().catch(() => ({})); const firstField = j.fields && Object.values(j.fields).flat()[0]; error = firstField || j.message || 'Could not create book'; } }).catch(() => { error = 'Could not create book. Check your connection and try again.'; })" {
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Title" }
                                input class="wb-input" name="title" x-model="title" placeholder="Shape Up" required;
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Subtitle" }
                                input class="wb-input" name="subtitle" x-model="subtitle" placeholder="Stop Running in Circles and Ship Work that Matters";
                            }
                            div class="flex flex-col gap-1" {
                                label class="text-xs font-semibold text-muted-foreground" { "Author" }
                                input class="wb-input" name="author" x-model="author" placeholder="Ryan Singer";
                            }
                            div class="flex flex-col gap-1.5" {
                                span class="text-xs font-semibold text-muted-foreground" { "Cover Color" }
                                div class="wb-swatch-row" {
                                    @for (value, label, swatch_cls) in themes {
                                        label class=(format!("wb-swatch {swatch_cls}")) title=(label) {
                                            input type="radio" name="theme" value=(value) x-model="theme";
                                            span x-show=(format!("theme === '{value}'")) x-cloak {
                                                (icons::check())
                                            }
                                            span class="wb-sr-only" { (label) }
                                        }
                                    }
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
                            p class="text-sm text-destructive m-0" x-show="error" x-text="error" x-cloak {}
                            div class="flex justify-end gap-2 pt-2" {
                                button type="submit" form="close-new-book-dialog" class="wb-btn" { "Cancel" }
                                button type="submit" class="wb-btn wb-btn-positive" { "Create Book" }
                            }
                        }
                    }
                }
            }
        }
    };

    let title = format!("Library · {}", account.name);
    let description = format!("Published books and drafts in {}.", account.name);
    // Absolute URLs come only from a pinned SLABS_PUBLIC_URL, never from the Host header.
    let seo = if ctx.has_pinned_public_url() {
        let canonical = ctx.public_url(None, crate::routes::web::show_bookshelf());
        layout::Seo::indexable(
            &canonical,
            &title,
            &description,
            "website",
            None,
            &serde_json::json!({
                "@context": "https://schema.org",
                "@type": "CollectionPage",
                "name": title,
                "description": description,
                "url": canonical,
            }),
        )?
    } else {
        layout::Seo::index()
    };
    Ok((
        jar,
        layout::page_with_seo(&ctx, &title, Some(&description), flash.as_ref(), seo, body),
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

        let guest_shelf = app.get("/").await;
        assert_eq!(guest_shelf.status, StatusCode::OK);
        assert!(!guest_shelf.text().contains("new-book-dialog"));

        let shelf = app.get_with_cookie("/", &cookie).await;
        assert_eq!(shelf.status, StatusCode::OK);
        let html = shelf.text();
        assert!(html.contains("Slabs Press"));
        assert!(html.contains("Welcome to Writebook"));
        assert!(html.contains("new-book-dialog"));
    }

    #[tokio::test]
    async fn setup_page_is_noindex_and_bookshelf_is_indexable() {
        let app = crate::test_app_with_public_url("https://books.example.com").await;

        let setup_html = app.get("/").await.text();
        assert!(setup_html.contains("content=\"noindex, follow\""));
        assert!(!setup_html.contains("rel=\"canonical\""));

        app.post_json(
            "/api/first_run",
            &json!({
                "account_name": "Seo Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;

        let shelf = app.get("/").await.text();
        assert!(shelf.contains("rel=\"canonical\" href=\"https://books.example.com/\""));
        assert!(shelf.contains("content=\"index, follow"));
        assert!(shelf.contains("rel=\"icon\""));
        assert!(shelf.contains("rel=\"apple-touch-icon\""));
    }

    #[tokio::test]
    async fn bookshelf_without_a_pinned_public_url_has_no_absolute_urls() {
        let app = crate::test_app().await;
        app.post_json(
            "/api/first_run",
            &json!({
                "account_name": "Seo Press",
                "admin_name": "Ada",
                "admin_email": "ada@example.com",
                "password": "super-secret-password"
            }),
        )
        .await;

        // Without SLABS_PUBLIC_URL the host would come from the request, so a forged Host
        // header must not reach a canonical link, Open Graph tag, or JSON-LD block.
        let shelf = app
            .request(
                axum::http::Request::get("/")
                    .header("host", "attacker.example")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .text();
        assert!(shelf.contains("content=\"index, follow"));
        assert!(!shelf.contains("rel=\"canonical\""));
        assert!(!shelf.contains("og:url"));
        assert!(!shelf.contains("application/ld+json"));
        assert!(!shelf.contains("attacker.example"));
    }
}
