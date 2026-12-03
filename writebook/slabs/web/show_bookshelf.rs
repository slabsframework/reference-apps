use axum::{
    extract::State,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use slabs::prelude::*;

pub fn slab() -> SlabDef {
    SlabDef::get("/", handle)
        .name("web.show_bookshelf")
        .summary("Bookshelf homepage with themed book covers, native <dialog> book creator, first-run prompt, and global search")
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
    published: bool,
    leaf_count: i64,
}

fn cover_classes(theme: &str) -> &'static str {
    match theme {
        "black" => "bg-zinc-900 text-zinc-50 border-zinc-700",
        "green" => "bg-emerald-700 text-emerald-50 border-emerald-500/60",
        "magenta" => "bg-fuchsia-700 text-fuchsia-50 border-fuchsia-500/60",
        "orange" => "bg-orange-600 text-orange-50 border-orange-400/60",
        "violet" => "bg-violet-700 text-violet-50 border-violet-500/60",
        "white" => "bg-zinc-100 text-zinc-900 border-zinc-300",
        _ => "bg-blue-700 text-blue-50 border-blue-500/60",
    }
}

async fn handle(State(ctx): State<AppCtx>, jar: CookieJar) -> SlabResult<Response> {
    let styles = ctx.assets.stylesheet_urls();
    let scripts = ctx.assets.behavior_urls();

    // slabs:allow-scan: accounts is a single-row singleton table
    let account: Option<AccountRow> = sqlx::query_as("SELECT name FROM accounts LIMIT 1")
        .fetch_optional(ctx.db.reader())
        .await?;

    let Some(account) = account else {
        let body = maud! {
            main class="mx-auto max-w-lg px-4 py-16" {
                section class="card p-8 space-y-6" {
                    header class="space-y-2" {
                        p class="text-xs font-semibold uppercase tracking-widest text-muted-foreground" { "Writebook on Slabs" }
                        h1 class="text-2xl font-bold tracking-tight" { "Set up your library" }
                        p class="text-sm text-muted-foreground" {
                            "Initialize your singleton Writebook account and first administrator via "
                            code class="font-mono text-xs" { "POST /api/first_run" }
                            " or submit the form below."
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
                        p class="text-sm text-destructive" x-show="error" x-text="error" {}
                        button class="btn w-full" type="submit" { "Create Library" }
                    }
                }
            }
        };
        return Ok(
            html::document("First Run · Writebook", &styles, &scripts, body).into_response(),
        );
    };

    let session = ctx.auth.optional_session(&jar).await?;

    let books: Vec<BookCard> = match &session {
        Some(s) if s.role == "admin" => {
            sqlx::query_as(
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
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
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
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
                "SELECT b.id, b.title, b.subtitle, b.author, b.slug, b.theme,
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
        div class="min-h-screen flex flex-col bg-background text-foreground"
            x-data="{ q: '', hits: [], searched: false }" {
            header class="border-b border-border bg-card/80 backdrop-blur" {
                div class="mx-auto max-w-6xl flex flex-wrap items-center justify-between gap-4 px-6 py-4" {
                    div class="flex items-center gap-3" {
                        a href="/" class="text-lg font-bold tracking-tight" { "📚 " (account.name) }
                        span class="badge-outline text-xs" { (books.len()) " books" }
                    }
                    form class="flex items-center gap-2 flex-1 max-w-md"
                         action="/api/search"
                         method="get"
                         "@submit.prevent"="fetch('/api/search?q=' + encodeURIComponent(q)).then(r => r.json()).then(d => { hits = d.results || []; searched = true; })" {
                        input class="input w-full"
                              type="search"
                              name="q"
                              x-model="q"
                              placeholder="Search across books..."
                              aria-label="Search books";
                        button class="btn-outline" type="submit" { "Search" }
                    }
                    div class="flex items-center gap-2" {
                        @if session.is_some() {
                            button class="btn"
                                   type="button"
                                   "@click"="document.getElementById('new-book-dialog').showModal()" {
                                "+ New Book"
                            }
                        } @else {
                            span class="badge-outline text-xs" { "Guest view" }
                        }
                        @if ctx.config.env.is_dev_or_test() {
                            a class="badge-outline hover:bg-accent" href="/_slabs/manifest" target="_blank" { "Manifest" }
                        }
                        button class="btn-sm-ghost"
                               type="button"
                               "@click"="document.documentElement.classList.toggle('dark')" { "◐" }
                    }
                }
            }

            main class="mx-auto w-full max-w-6xl flex-1 px-6 py-10 space-y-8" {
                section x-show="searched" class="card p-5 space-y-3" {
                    div class="flex items-center justify-between" {
                        h2 class="text-sm font-semibold" { "Search Results" }
                        button type="button" class="btn-sm-ghost" "@click"="searched = false; hits = []; q = ''" { "Clear" }
                    }
                    template x-if="hits.length === 0" {
                        p class="text-sm text-muted-foreground" { "No matching pages found." }
                    }
                    ul class="divide-y divide-border" {
                        template x-for="hit in hits" ":key"="hit.leaf_id" {
                            li class="py-2.5 flex flex-col gap-0.5" {
                                a class="font-medium hover:underline"
                                  ":href"="'/b/' + hit.book_id + '/' + hit.book_slug + '/' + hit.leaf_id + '/' + hit.slug"
                                  x-text="hit.title" {}
                                span class="text-xs text-muted-foreground" x-text="hit.book_title + ' — ' + hit.snippet" {}
                            }
                        }
                    }
                }

                @if books.is_empty() {
                    section class="card p-12 text-center space-y-3" {
                        h2 class="text-lg font-semibold" { "Your bookshelf is empty" }
                        p class="text-sm text-muted-foreground" {
                            "Publish a book or create your first draft to begin writing."
                        }
                    }
                } @else {
                    section class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-6" {
                        @for book in &books {
                            a href=(format!("/b/{}/{}", book.id, book.slug))
                              class=(format!("group relative flex flex-col justify-between rounded-r-xl rounded-l-sm border-l-8 border p-6 min-h-60 shadow-sm transition hover:-translate-y-0.5 hover:shadow-md {}", cover_classes(&book.theme))) {
                                div class="space-y-2" {
                                    div class="flex items-center justify-between gap-2 text-xs opacity-80" {
                                        span class="uppercase tracking-wider font-medium" {
                                            @if book.published { "Published" } @else { "Private" }
                                        }
                                        span { (book.leaf_count) " leaves" }
                                    }
                                    h2 class="text-xl font-bold tracking-tight leading-snug group-hover:underline" {
                                        (book.title)
                                    }
                                    @if !book.subtitle.is_empty() {
                                        p class="text-sm opacity-85 line-clamp-3" { (book.subtitle) }
                                    }
                                }
                                div class="pt-4 border-t border-current/15 text-xs font-medium opacity-90" {
                                    @if book.author.is_empty() {
                                        "Writebook Edition"
                                    } @else {
                                        "By " (book.author)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            dialog id="new-book-dialog" class="card m-auto w-full max-w-md p-6 space-y-4 backdrop:bg-black/60" {
                header class="flex items-center justify-between" {
                    h2 class="text-lg font-semibold" { "New Book" }
                    form method="dialog" {
                        button type="submit" class="btn-sm-ghost" aria-label="Close" { "✕" }
                    }
                }
                form id="close-new-book-dialog" method="dialog" {}
                form class="form space-y-3"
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
                        label class="text-xs font-medium text-muted-foreground" { "Cover Theme" }
                        select class="select w-full" name="theme" x-model="theme" {
                            option value="blue" { "Blue" }
                            option value="black" { "Black" }
                            option value="green" { "Green" }
                            option value="magenta" { "Magenta" }
                            option value="orange" { "Orange" }
                            option value="violet" { "Violet" }
                            option value="white" { "White" }
                        }
                    }
                    div class="flex items-center gap-4 text-sm pt-1" {
                        label class="flex items-center gap-2 cursor-pointer" {
                            input type="checkbox" x-model="published";
                            span { "Published publicly" }
                        }
                        label class="flex items-center gap-2 cursor-pointer" {
                            input type="checkbox" x-model="everyone_access";
                            span { "Everyone in library" }
                        }
                    }
                    p class="text-sm text-destructive" x-show="error" x-text="error" {}
                    div class="flex justify-end gap-2 pt-2" {
                        button type="submit" form="close-new-book-dialog" class="btn-outline" { "Cancel" }
                        button type="submit" class="btn" { "Create Book" }
                    }
                }
            }
        }
    };

    Ok(html::document(
        &format!("Bookshelf · {}", account.name),
        &styles,
        &scripts,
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
