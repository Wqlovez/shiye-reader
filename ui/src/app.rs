//! Root component, global overlays and application-level effects.

use crate::bridge;
use crate::components::*;
use crate::import_layer::ImportLayer;
use crate::library::LibraryView;
use crate::reader::ReaderView;
use crate::state::*;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use reader_model::*;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn App() -> impl IntoView {
    let ctx = AppCtx::new();
    provide_context(ctx);

    // Native hardware back calls the single UI handler installed here.
    bridge::set_back_handler(move || back_pressed(ctx));

    // Load preferences, library and apply effective appearance once at mount.
    Effect::new(move |_| {
        initialize_app(ctx);
    });
    // Keep following the system light/dark setting only while the preference
    // is "system"; polling also catches changes made while the WebView slept.
    Effect::new(move |_| {
        spawn_local(async move {
            loop {
                TimeoutFuture::new(1400).await;
                let dark = bridge::system_prefers_dark();
                if ctx.system_dark.get_untracked() != dark {
                    set_system_dark(ctx, dark);
                }
            }
        });
    });
    // Apply CSS variables whenever prefs/system light-dark changes.
    Effect::new(move |_| {
        let preferences = ctx.prefs.get();
        let dark = ctx.system_dark.get();
        bridge::apply_appearance(&preferences, effective_theme(&preferences, dark));
    });

    view! {
        <div class="app-root">
            {move || match ctx.screen.get() {
                Screen::Library => view! { <LibraryView /> }.into_any(),
                Screen::Reader => view! {
                    <For
                        each={move || ctx.reader_open.get().into_iter().collect::<Vec<_>>()}
                        key={|open| open.session_id.clone()}
                        children={move |open| view! { <ReaderView response=open /> }}
                    />
                }.into_any(),
            }}
            <ImportLayer />
            <GlobalDialogs />
            <ToastHost />
            <OpeningOverlay />
        </div>
    }
}

#[component]
fn ToastHost() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || ctx.toast.get().map(|toast| view! {
            <div class="toast" role="status" aria-live="polite">{toast.text}</div>
        })}
    }
}

#[component]
fn OpeningOverlay() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || ctx.opening_book.get().map(|_| view! {
            <div class="opening-overlay" role="status" aria-live="polite">
                <div class="boot-mark"><Icon name="book" size=28 /></div>
                <Spinner label="正在打开书籍" />
                <p>"正在翻开这本书…"</p>
            </div>
        })}
    }
}

fn short_title(title: &str, max: usize) -> String {
    let mut out: String = title.chars().take(max).collect();
    if title.chars().count() > max {
        out.push('…');
    }
    out
}

#[component]
fn GlobalDialogs() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let removing = RwSignal::new(false);
    view! {
        {move || {
            let Some(dialog) = ctx.dialog.get() else {
                return ().into_any();
            };
            match dialog {
                Dialog::Remove(book) => {
                    let book_id = book.id.clone();
                    let cancel = move |_| {
                        if !removing.get_untracked() {
                            close_dialog(ctx);
                        }
                    };
                    let remove = move |_| {
                        if removing.get_untracked() {
                            return;
                        }
                        let book_id = book_id.clone();
                        removing.set(true);
                        spawn_local(async move {
                            match bridge::remove_book(&book_id).await {
                                Ok(()) => {
                                    removing.set(false);
                                    ctx.dialog.set(None);
                                    ctx.library_menu.set(None);
                                    ctx.focus_return_id.set(String::new());
                                    show_toast(ctx, "已从书架移除");
                                    refresh_library(ctx);
                                    spawn_local(async move {
                                        TimeoutFuture::new(85).await;
                                        bridge::scroll_to_top();
                                    });
                                }
                                Err(error) => {
                                    removing.set(false);
                                    open_error_dialog(ctx, error_title(&error, false), error, "");
                                }
                            }
                        });
                    };
                    view! {
                        <div class="modal-layer" role="presentation">
                            <div class="modal-backdrop" on:click=cancel></div>
                            <div class="modal-wrap">
                                <section
                                    class="modal-card info-dialog"
                                    role="alertdialog"
                                    aria-modal="true"
                                    aria-labelledby="remove-title"
                                    aria-describedby="remove-copy"
                                >
                                    <div class="modal-icon error-icon" aria-hidden="true"><Icon name="trash" size=26 /></div>
                                    <p class="modal-eyebrow">"移除本地副本"</p>
                                    <h2 class="modal-title" id="remove-title">{format!("从书架移除《{}》？", short_title(&book.title, 30))}</h2>
                                    <p class="modal-copy" id="remove-copy">"会删除本机副本和阅读进度，原文件保留。"</p>
                                    <p class="error-context">"只会删除拾页里的副本与阅读记录，手机中的原文件不会被修改或删除。之后重新导入同一文件，会作为一本新书。"</p>
                                    <div class="modal-actions">
                                        <button
                                            type="button"
                                            id="dialog-default"
                                            class="btn btn-secondary"
                                            disabled=move || removing.get()
                                            on:click=cancel
                                        >
                                            "取消"
                                        </button>
                                        <button
                                            type="button"
                                            class="btn btn-danger"
                                            disabled=move || removing.get()
                                            on:click=remove
                                        >
                                            {move || if removing.get() { "正在移除…" } else { "移除" }}
                                        </button>
                                    </div>
                                </section>
                            </div>
                        </div>
                    }.into_any()
                }
                Dialog::Error { title, error } => {
                    let dismiss = move |_| {
                        ctx.dialog.set(None);
                        if ctx.dialog.get_untracked().is_some() {
                            ctx.dialog.set(None);
                        }
                        let target = ctx.focus_return_id.get_untracked();
                        if !target.is_empty() {
                            spawn_local(async move {
                                TimeoutFuture::new(40).await;
                                bridge::focus_by_id(&target);
                            });
                        }
                    };
                    let detail = error.detail.clone().filter(|value| !value.trim().is_empty());
                    let message = error_message(&error);
                    let retry_hint = if error.retryable {
                        "可以稍后再试；你的书和阅读进度都还在。"
                    } else {
                        "你的书架和其他书籍不受影响。"
                    };
                    view! {
                        <div class="modal-layer" role="presentation">
                            <div class="modal-backdrop" on:click=dismiss></div>
                            <div class="modal-wrap">
                                <section
                                    class="modal-card error-dialog"
                                    role="alertdialog"
                                    aria-modal="true"
                                    aria-labelledby="global-error-title"
                                    aria-describedby="global-error-message"
                                >
                                    <div class="modal-icon error-icon" aria-hidden="true"><Icon name="info" size=28 /></div>
                                    <p class="modal-eyebrow">"没有丢失任何书籍"</p>
                                    <h2 class="modal-title" id="global-error-title">{title}</h2>
                                    <p class="modal-copy" id="global-error-message">{message}</p>
                                    {detail.map(|detail| view! { <p class="error-detail">{detail}</p> })}
                                    <p class="error-context">{retry_hint}</p>
                                    <div class="modal-actions">
                                        <button
                                            type="button"
                                            id="dialog-default"
                                            class="btn btn-primary btn-block"
                                            on:click=dismiss
                                        >
                                            "知道了"
                                        </button>
                                    </div>
                                </section>
                            </div>
                        </div>
                    }.into_any()
                }
            }
        }}
    }
}
