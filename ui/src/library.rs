//! The shelf: the only home screen, intentionally just books and two actions.

use crate::bridge;
use crate::components::*;
use crate::state::*;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use reader_model::*;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn LibraryView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();

    let toggle_search = move |_| {
        if ctx.search_open.get_untracked() {
            close_search(ctx);
        } else {
            let scroll = web_sys::window()
                .and_then(|window| window.scroll_y().ok())
                .unwrap_or(0.0);
            ctx.library_scroll.set(scroll);
            ctx.search_open.set(true);
            focus_later("library-search-input", 55);
        }
    };
    let import_click = move |_| start_import_flow(ctx, None);
    let retry_click = move |_| refresh_library(ctx);
    let clear_search = move |_| {
        ctx.query.set(String::new());
        start_books_fetch(ctx, String::new(), false, 0);
        focus_later("library-search-input", 35);
    };
    let close_search_click = move |_| close_search(ctx);
    let search_input = move |ev: web_sys::Event| {
        let value = event_target_value(&ev);
        ctx.query.set(value.clone());
        start_books_fetch(ctx, value, false, 170);
    };
    let load_more = move |_| {
        start_books_fetch(ctx, ctx.query.get_untracked(), true, 0);
    };
    let empty_shelf = move || {
        !ctx.books_loading.get()
            && ctx.library_error.get().is_none()
            && ctx.query.get().trim().is_empty()
            && ctx.books.get().is_empty()
    };

    view! {
        <div class="library-view">
            <div class="library-top">
                <header class="library-header">
                    <h1 class="library-title">"书架"</h1>
                    <div class="header-actions">
                        <button
                            type="button"
                            class="icon-btn header-icon-btn"
                            aria-label=move || if ctx.search_open.get() { "关闭搜索" } else { "搜索书架" }
                            aria-expanded=move || ctx.search_open.get().to_string()
                            on:click=toggle_search
                        >
                            <Icon name="search" size=23 />
                        </button>
                        <Show when=move || !empty_shelf()>
                            <button
                                type="button"
                                id="library-import-btn"
                                class="btn btn-primary import-pill"
                                disabled=move || ctx.import_starting.get() || ctx.opening_book.get().is_some()
                                on:click=import_click
                            >
                                {move || if ctx.import_starting.get() {
                                    view! { <Spinner label="正在打开文件选择器" /> }.into_any()
                                } else {
                                    view! { <Icon name="plus" size=19 /> }.into_any()
                                }}
                                <span>"导入"</span>
                            </button>
                        </Show>
                    </div>
                </header>
                <Show when=move || ctx.search_open.get()>
                    <div class="search-row">
                        <div class="search-field">
                            <span class="search-field-icon" aria-hidden="true"><Icon name="search" size=19 /></span>
                            <input
                                id="library-search-input"
                                class="search-input"
                                type="search"
                                placeholder="搜索书名"
                                aria-label="搜索书名"
                                autocomplete="off"
                                autocapitalize="off"
                                spellcheck="false"
                                prop:value=move || ctx.query.get()
                                on:input=search_input
                            />
                            {move || (!ctx.query.get().trim().is_empty()).then(|| view! {
                                <button type="button" class="search-clear" aria-label="清空搜索" on:click=clear_search>
                                    <Icon name="close" size=18 />
                                </button>
                            })}
                        </div>
                        <button type="button" class="text-button search-cancel" on:click=close_search_click>"完成"</button>
                    </div>
                </Show>
            </div>

            <main class="library-main">
                {move || {
                    if ctx.books_loading.get() {
                        return view! {
                            <div class="center-state" role="status">
                                <Spinner label="正在打开书架" />
                                <p class="state-copy">"正在打开书架…"</p>
                            </div>
                        }.into_any();
                    }
                    if let Some(message) = ctx.library_error.get() {
                        return view! {
                            <div class="center-state" role="alert">
                                <div class="state-icon"><Icon name="info" size=26 /></div>
                                <h2 class="state-title">"书架暂时打不开"</h2>
                                <p class="state-copy">{message}</p>
                                <button type="button" class="btn btn-primary" on:click=retry_click>"重试"</button>
                            </div>
                        }.into_any();
                    }
                    if ctx.books.get().is_empty() {
                        if !ctx.query.get().trim().is_empty() {
                            return view! {
                                <div class="center-state search-empty">
                                    <div class="state-icon soft"><Icon name="search" size=26 /></div>
                                    <h2 class="state-title">"没有找到这本书"</h2>
                                    <p class="state-copy">"换个书名试试，或者清空搜索查看全部书籍。"</p>
                                    <button type="button" class="btn btn-secondary" on:click=clear_search>"清空搜索"</button>
                                </div>
                            }.into_any();
                        }
                        return view! {
                            <div class="empty-state">
                                <img class="empty-art" src="empty-shelf.png" alt="" draggable="false" />
                                <h2 class="empty-title">"还没有书。导入一本，随时接着读。"</h2>
                                <p class="empty-subtitle">"文件只保存在这台手机里，离线也能读。"</p>
                                <button
                                    type="button"
                                    id="empty-import-btn"
                                    class="btn btn-primary btn-large empty-import"
                                    disabled=move || ctx.import_starting.get()
                                    on:click=import_click
                                >
                                    {move || if ctx.import_starting.get() {
                                        view! { <Spinner label="正在打开文件选择器" /> }.into_any()
                                    } else {
                                        view! { <Icon name="plus" size=20 /> }.into_any()
                                    }}
                                    <span>"导入文件"</span>
                                </button>
                                <p class="format-hint">"支持 MD · TXT · EPUB 文件"</p>
                            </div>
                        }.into_any();
                    }
                    let book_views = ctx
                        .books
                        .get()
                        .into_iter()
                        .map(|book| view! { <BookRow book=book /> })
                        .collect_view();
                    view! {
                        <div class="book-list" role="list" aria-label="书籍列表">
                            {book_views}
                        </div>
                        <div class="list-footer">
                            {move || {
                                if let Some(_) = ctx.next_cursor.get() {
                                    view! {
                                        <button
                                            type="button"
                                            id="load-more-books"
                                            class="btn btn-secondary btn-small"
                                            disabled=move || ctx.books_fetching.get()
                                            on:click=load_more
                                        >
                                            {move || if ctx.books_fetching.get() { "正在加载…" } else { "加载更多" }}
                                        </button>
                                    }.into_any()
                                } else {
                                    view! { <p class="list-end">{format!("共 {} 本 · 按最近阅读排序", ctx.books_total.get())}</p> }.into_any()
                                }
                            }}
                        </div>
                    }.into_any()
                }}
            </main>
            <LibraryMenu />
        </div>
    }
}

#[component]
fn BookRow(book: BookCard) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let open_label = format!("继续阅读《{}》", book.title);
    let subtitle = book
        .chapter_title
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| book.author.clone())
        .unwrap_or_else(|| "尚未开始".to_string());
    let progress_width = format!("{:.1}%", (book.progress.clamp(0.0, 1.0) * 100.0));
    let percent = percent_text(book.progress);
    let percent_aria = format!("阅读进度 {percent}");
    let has_progress = book.has_progress;
    let format_label = book.format.label();
    let format_class = format!("format-label format-{}", book.format.as_str());
    let click_id = book.id.clone();
    let key_id = book.id.clone();
    let menu_book = book.clone();
    let menu_click = move |_| open_library_menu(ctx, menu_book.clone());

    view! {
        <article class="book-row" role="listitem">
            <div
                class="book-row-main"
                role="button"
                tabindex="0"
                aria-label=open_label
                on:click=move |_| {
                    let book_id = click_id.clone();
                    spawn_local(async move {
                        open_and_enter(ctx, book_id).await;
                    });
                }
                on:keydown=move |ev| {
                    if ev.key() == "Enter" || ev.key() == " " {
                        ev.prevent_default();
                        let book_id = key_id.clone();
                        spawn_local(async move {
                            open_and_enter(ctx, book_id).await;
                        });
                    }
                }
            >
                <CoverArt book=book.clone() />
                <span class="book-info">
                    <span class="book-title">{book.title.clone()}</span>
                    <span class="book-subtitle">{subtitle}</span>
                    <span class="book-meta">
                        <span class=format_class>{format_label}</span>
                        <span class="book-progress">
                            {if has_progress {
                                view! {
                                    <span class="progress-track" aria-hidden="true">
                                        <span class="progress-fill" style=format!("width: {progress_width}")></span>
                                    </span>
                                }.into_any()
                            } else {
                                ().into_any()
                            }}
                            <span class="percent-text" aria-label=percent_aria>{percent}</span>
                        </span>
                    </span>
                </span>
            </div>
            <button
                type="button"
                id=format!("book-more-{}", book.id)
                class="icon-btn row-more"
                aria-label=format!("《{}》的更多操作", book.title)
                aria-haspopup="dialog"
                on:click=menu_click
            >
                <Icon name="more" size=24 />
            </button>
        </article>
    }
}

#[component]
fn LibraryMenu() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || {
            let Some(book) = ctx.library_menu.get() else {
                return ().into_any();
            };
            let ctx_close = ctx;
            let ctx_remove = ctx;
            let remove_book = book.clone();
            let remove_click = move |_| {
                let next_book = remove_book.clone();
                let next_id = next_id(ctx_remove);
                ctx_remove.import_ui.set(None);
                // Replace the sheet with the confirmation dialog without a
                // temporary focus bounce back to the kebab button.
                ctx_remove.reader_jump.set(None);
                ctx_remove.library_menu.set(None);
                ctx_remove.focus_return_id.set(format!("book-more-{}", next_book.id));
                ctx_remove.dialog.set(Some(Dialog::Remove(next_book)));
                let _ = next_id;
                focus_later("dialog-default", 45);
            };
            let author = book.author.clone().unwrap_or_else(|| "未知作者".to_string());
            let progress_text = if book.has_progress {
                percent_text(book.progress)
            } else {
                "尚未开始".to_string()
            };
            let encoding_row = book.encoding.clone().map(|encoding| view! {
                <div class="detail-row"><dt>"编码"</dt><dd>{encoding.to_uppercase()}</dd></div>
            });
            view! {
                <div class="overlay sheet-overlay">
                    <div
                        class="sheet-backdrop"
                        on:click=move |_| close_library_menu(ctx_close)
                    ></div>
                    <section
                        class="sheet menu-sheet"
                        role="dialog"
                        aria-modal="true"
                        aria-labelledby="book-menu-title"
                    >
                        <div class="sheet-grabber" aria-hidden="true"></div>
                        <header class="sheet-header">
                            <h2 id="book-menu-title">"书籍信息"</h2>
                            <button
                                id="sheet-close-button"
                                type="button"
                                class="icon-btn"
                                aria-label="关闭"
                                on:click=move |_| close_library_menu(ctx_close)
                            >
                                <Icon name="close" size=22 />
                            </button>
                        </header>
                        <div class="sheet-body menu-body">
                            <div class="menu-book-head">
                                <CoverArt book=book.clone() />
                                <div class="menu-book-title-wrap">
                                    <h3 class="menu-book-title">{book.title.clone()}</h3>
                                    <p class="menu-book-author">{author}</p>
                                </div>
                            </div>
                            <dl class="book-details">
                                <div class="detail-row"><dt>"格式"</dt><dd>{book.format.label()}</dd></div>
                                <div class="detail-row"><dt>"大小"</dt><dd>{format_size(book.size_bytes)}</dd></div>
                                <div class="detail-row"><dt>"导入日期"</dt><dd>{format_timestamp(book.imported_at)}</dd></div>
                                {encoding_row}
                                <div class="detail-row"><dt>"阅读进度"</dt><dd>{progress_text}</dd></div>
                            </dl>
                            <button
                                type="button"
                                id="book-remove-action"
                                class="menu-action danger"
                                on:click=remove_click
                            >
                                <Icon name="trash" size=20 />
                                <span class="menu-action-text">"从书架移除"</span>
                                <span class="menu-action-note">"只删除本机副本"</span>
                            </button>
                            <p class="menu-footnote">"原文件不会被修改或删除。阅读记录仅保存在这台手机上。"</p>
                        </div>
                    </section>
                </div>
            }.into_any()
        }}
    }
}
