//! Import progress, encoding confirmation, duplicate and error dialogs.
//! The layer is driven entirely by `AppCtx.import_ui`; it never holds a second
//! copy of task state.

use crate::components::*;
use crate::state::*;
use leptos::prelude::*;
use reader_model::*;

fn encoding_label(encoding: &str) -> String {
    match encoding {
        "utf-8" => "UTF-8".into(),
        "utf-16le" => "UTF-16 LE".into(),
        "utf-16be" => "UTF-16 BE".into(),
        "gb18030" => "GB18030".into(),
        "gbk" => "GBK".into(),
        "big5" => "Big5".into(),
        other => other.to_uppercase(),
    }
}

fn format_label(format: BookFormat) -> &'static str {
    match format {
        BookFormat::Txt => "TXT · 纯文本",
        BookFormat::Md => "MD · Markdown",
        BookFormat::Epub => "EPUB · 电子书",
    }
}

#[component]
pub fn ImportLayer() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || {
            if ctx.import_starting.get() && ctx.import_ui.get().is_none() {
                return view! {
                    <div class="modal-layer">
                        <div class="modal-backdrop"></div>
                        <div class="modal-wrap">
                            <div class="modal-card import-progress-card" role="status">
                                <div class="modal-icon"><Spinner label="正在准备" /></div>
                                <h2 class="modal-title">"正在准备…"</h2>
                                <p class="modal-copy">"马上就好。"</p>
                            </div>
                        </div>
                    </div>
                }.into_any();
            }
            let Some(ui) = ctx.import_ui.get() else {
                return ().into_any();
            };
            match ui.snapshot.phase {
                ImportPhase::Preview => view! { <EncodingDialog ui=ui /> }.into_any(),
                ImportPhase::Existing => view! { <ExistingDialog ui=ui /> }.into_any(),
                ImportPhase::Failed => view! { <ImportErrorDialog ui=ui /> }.into_any(),
                ImportPhase::Ready => view! { <ImportProgress ui=ui /> }.into_any(),
                _ => view! { <ImportProgress ui=ui /> }.into_any(),
            }
        }}
    }
}

#[component]
fn ImportProgress(ui: ImportUi) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let snapshot = ui.snapshot;
    let redecode = ui.redecode;
    let (title, detail) = match snapshot.phase {
        ImportPhase::Picking => (
            "等待选择文件",
            "请在系统文件选择器里选择一本 MD、TXT 或 EPUB 书。",
        ),
        ImportPhase::Copying => (
            "正在读取文件…",
            "正在把所选文件复制到应用私有目录，原文件不会改变。",
        ),
        ImportPhase::Checking => ("正在检查文件…", "确认文件格式、计算摘要，并检查文字编码。"),
        ImportPhase::Indexing => (
            "正在整理章节…",
            "正在生成目录、正文与图片索引，长书需要多等一会儿。",
        ),
        ImportPhase::Committing => ("正在保存到书架…", "即将完成，请保持应用打开。"),
        _ => ("正在处理…", "请稍候。"),
    };
    let heading = if redecode {
        "正在更新编码"
    } else {
        "正在导入"
    };
    let file_label = snapshot
        .display_name
        .clone()
        .or(snapshot.title.clone())
        .unwrap_or_else(|| "所选文件".to_string());
    let file_label_title = file_label.clone();
    let file_label_text = file_label.clone();
    let determinate = snapshot.total.map(|total| total > 0).unwrap_or(false)
        && matches!(
            snapshot.phase,
            ImportPhase::Indexing | ImportPhase::Committing
        );
    let width_percent = match snapshot.total {
        Some(total) if total > 0 => {
            ((snapshot.completed.min(total) as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
        }
        _ => 0.0,
    };
    let can_cancel = snapshot.phase.accepts_cancel();
    let cancel_click = move |_| cancel_current_import(ctx);
    view! {
        <div class="modal-layer" role="presentation">
            <div class="modal-backdrop"></div>
            <div class="modal-wrap">
                <section
                    class="modal-card import-progress-card"
                    role="dialog"
                    aria-modal="true"
                    aria-labelledby="import-progress-title"
                    aria-describedby="import-progress-detail"
                >
                    <div class="modal-icon import-modal-icon" aria-hidden="true"><Icon name="book" size=28 /></div>
                    <p class="modal-eyebrow">{heading}</p>
                    <h2 class="modal-title" id="import-progress-title">{title}</h2>
                    <p class="modal-copy" id="import-progress-detail">{detail}</p>
                    <p class="import-file-name" title=file_label_title>{file_label_text}</p>
                    <div
                        class=if determinate { "progress-bar" } else { "progress-bar indeterminate" }
                        role="progressbar"
                        aria-label="导入进度"
                        aria-valuemin="0"
                        aria-valuemax="100"
                        aria-valuenow=if determinate { format!("{:.0}", width_percent) } else { "0".into() }
                    >
                        <span class="progress-fill" style=format!("width: {:.1}%", width_percent)></span>
                    </div>
                    <Show when=move || snapshot.phase == ImportPhase::Committing>
                        <p class="progress-note">"正在完成最后一步，此时不能取消。"</p>
                    </Show>
                    <Show when=move || can_cancel>
                        <button
                            type="button"
                            id="import-cancel-button"
                            class="btn btn-secondary btn-block"
                            on:click=cancel_click
                        >
                            "取消"
                        </button>
                    </Show>
                </section>
            </div>
        </div>
    }
}

#[component]
fn EncodingDialog(ui: ImportUi) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let job_id = ui.snapshot.job_id.clone();
    let redecode = ui.redecode;
    let loading = ui.preview_loading;
    let confirming = ui.confirming;
    let preview = ui.preview.clone();
    let preview_error = ui.preview_error.clone();
    let selected_encoding = ui.selected_encoding.clone();
    let selected_format = ui.selected_format;
    let candidates = {
        let mut list = ui.snapshot.encoding_candidates.clone();
        if !list.iter().any(|item| item == &selected_encoding) {
            list.insert(0, selected_encoding.clone());
        }
        if list.is_empty() {
            list = vec![
                "utf-8".into(),
                "gb18030".into(),
                "gbk".into(),
                "big5".into(),
            ];
        }
        list
    };
    let format_choices = if ui.snapshot.format_choices.is_empty() {
        selected_format.into_iter().collect::<Vec<_>>()
    } else {
        ui.snapshot.format_choices.clone()
    };
    let book_title = ui
        .snapshot
        .title
        .clone()
        .or_else(|| ui.snapshot.display_name.clone())
        .unwrap_or_else(|| "这份文档".to_string());
    Effect::new(move |_| {
        focus_if_outside_later("encoding-dialog", "encoding-dialog", 75);
    });
    let cancel_click = move |_| cancel_current_import(ctx);
    let confirm_click = move |_| confirm_preview(ctx);
    let retry_preview = move |_| load_preview(ctx, job_id.clone());
    let encoding_buttons = candidates
        .iter()
        .map(|encoding| {
            let value = encoding.clone();
            let current = encoding == &selected_encoding;
            let click_value = value.clone();
            view! {
                <button
                    type="button"
                    class="chip"
                    aria-pressed=current.to_string()
                    disabled=confirming
                    on:click=move |_| select_preview_encoding(ctx, click_value.clone())
                >
                    {encoding_label(&value)}
                </button>
            }
        })
        .collect_view();
    let format_buttons = format_choices
        .iter()
        .map(|format| {
            let value = *format;
            let current = selected_format == Some(value);
            view! {
                <button
                    type="button"
                    class="chip format-chip"
                    aria-pressed=current.to_string()
                    disabled=confirming
                    on:click=move |_| select_preview_format(ctx, value)
                >
                    {format_label(value)}
                </button>
            }
        })
        .collect_view();
    let snippets_view = match &preview {
        Some(preview) => preview
            .snippets
            .iter()
            .filter(|snippet| !snippet.text.is_empty())
            .map(|snippet| {
                view! {
                    <div class="preview-snippet">
                        <span class="preview-snippet-label">{snippet.label.clone()}</span>
                        <pre class="preview-snippet-text">{snippet.text.clone()}</pre>
                    </div>
                }
            })
            .collect_view()
            .into_any(),
        None => ().into_any(),
    };
    let primary_label = if confirming {
        if redecode {
            "正在更新…"
        } else {
            "正在导入…"
        }
    } else if redecode {
        "确认并更新"
    } else {
        "确认并导入"
    };
    let primary_disabled = loading || confirming || preview.is_none();
    let show_format_choice = format_choices.len() > 1;
    view! {
        <div class="modal-layer" role="presentation">
            <div class="modal-backdrop"></div>
            <div class="modal-wrap">
                <section
                    id="encoding-dialog"
                    class="modal-card encoding-modal"
                    role="dialog"
                    aria-modal="true"
                    aria-labelledby="encoding-title"
                    tabindex="-1"
                >
                    <p class="modal-eyebrow">
                        {if redecode {
                            format!("更改编码 · 《{}》", truncate(&book_title, 20))
                        } else {
                            format!("导入前确认 · {}", truncate(&book_title, 22))
                        }}
                    </p>
                    <h2 class="modal-title" id="encoding-title">"这段文字显示正常吗？"</h2>
                    <p class="modal-copy">"选对编码，正文才不会变成乱码。切换选项可立即查看同一段文字。"</p>

                    {if show_format_choice {
                        view! {
                            <div class="encoding-section">
                                <h3 class="field-heading">"文件格式"</h3>
                                <div class="chip-row" role="group" aria-label="选择文件格式">{format_buttons}</div>
                            </div>
                        }.into_any()
                    } else {
                        ().into_any()
                    }}
                    <div class="encoding-section">
                        <h3 class="field-heading">"文字编码"</h3>
                        <div class="chip-row" role="group" aria-label="选择文字编码">{encoding_buttons}</div>
                    </div>
                    <div class="encoding-preview" aria-live="polite">
                        {if loading {
                            view! {
                                <div class="preview-loading">
                                    <Spinner label="正在生成预览" />
                                    <span>"正在生成预览…"</span>
                                </div>
                            }.into_any()
                        } else if let Some(message) = preview_error.clone() {
                            view! {
                                <div class="preview-error">
                                    <p>{message}</p>
                                    <button type="button" class="btn btn-secondary btn-small" on:click=retry_preview>"重试预览"</button>
                                </div>
                            }.into_any()
                        } else {
                            snippets_view
                        }}
                    </div>
                    <p class="encoding-footnote">"只显示开头和中段的一小段。确认后会完整解码；原文件不会被改写。"</p>
                    <div class="modal-actions">
                        <button
                            type="button"
                            id="encoding-cancel"
                            class="btn btn-secondary"
                            disabled=confirming
                            on:click=cancel_click
                        >
                            "取消"
                        </button>
                        <button
                            type="button"
                            id="encoding-confirm"
                            class="btn btn-primary"
                            disabled=primary_disabled
                            on:click=confirm_click
                        >
                            <Show when=move || confirming>
                                <Spinner label="正在处理" />
                            </Show>
                            <span>{primary_label}</span>
                        </button>
                    </div>
                </section>
            </div>
        </div>
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push('…');
    }
    out
}

#[component]
fn ExistingDialog(ui: ImportUi) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    Effect::new(move |_| {
        focus_later("existing-continue", 80);
    });
    let title = ui
        .snapshot
        .title
        .clone()
        .or_else(|| ui.snapshot.display_name.clone())
        .unwrap_or_else(|| "这本书".to_string());
    let stay_click = move |_| close_import_dialog(ctx);
    let continue_click = move |_| continue_existing_book(ctx);
    view! {
        <div class="modal-layer" role="presentation">
            <div class="modal-backdrop" on:click=stay_click></div>
            <div class="modal-wrap">
                <section
                    class="modal-card info-dialog"
                    role="dialog"
                    aria-modal="true"
                    aria-labelledby="existing-title"
                    aria-describedby="existing-copy"
                >
                    <div class="modal-icon soft" aria-hidden="true"><Icon name="check" size=28 /></div>
                    <p class="modal-eyebrow">"内容相同的文件"</p>
                    <h2 class="modal-title" id="existing-title">"已在书架"</h2>
                    <p class="modal-copy" id="existing-copy">
                        {format!("《{}》已经在书架里了，之前的阅读进度会保留。", truncate(&title, 36))}
                    </p>
                    <div class="modal-actions">
                        <button type="button" id="existing-stay" class="btn btn-secondary" on:click=stay_click>"留在书架"</button>
                        <button type="button" id="existing-continue" class="btn btn-primary" on:click=continue_click>"继续阅读"</button>
                    </div>
                </section>
            </div>
        </div>
    }
}

#[component]
fn ImportErrorDialog(ui: ImportUi) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    Effect::new(move |_| {
        focus_later("import-error-primary", 80);
    });
    let error = ui
        .snapshot
        .error
        .clone()
        .unwrap_or_else(|| ReaderError::internal("import", "任务没有返回具体原因"));
    let redecode = ui.redecode;
    let title = if redecode {
        "编码没有更新"
    } else {
        error_title(&error, true)
    };
    let message = error_message(&error);
    let detail = error
        .detail
        .clone()
        .filter(|value| !value.trim().is_empty());
    let close_click = move |_| close_import_dialog(ctx);
    let retry_click = move |_| retry_import(ctx);
    let retry_label = if redecode { "重试" } else { "重新选择" };
    view! {
        <div class="modal-layer" role="presentation">
            <div class="modal-backdrop" on:click=close_click></div>
            <div class="modal-wrap">
                <section
                    class="modal-card error-dialog"
                    role="alertdialog"
                    aria-modal="true"
                    aria-labelledby="import-error-title"
                    aria-describedby="import-error-message"
                >
                    <div class="modal-icon error-icon" aria-hidden="true"><Icon name="info" size=28 /></div>
                    <p class="modal-eyebrow">{if redecode { "原来的版本仍然可以阅读" } else { "没有添加任何书籍" }}</p>
                    <h2 class="modal-title" id="import-error-title">{title}</h2>
                    <p class="modal-copy error-message" id="import-error-message">{message}</p>
                    {detail.map(|detail| view! { <p class="error-detail">{detail}</p> })}
                    {if redecode {
                        view! { <p class="error-context">"原来的版本和阅读位置都还在，你可以重试或关闭后再选。"</p> }.into_any()
                    } else {
                        view! { <p class="error-context">"原文件没有被修改，可以换一份文件再试。"</p> }.into_any()
                    }}
                    <div class="modal-actions">
                        <button type="button" id="import-error-close" class="btn btn-secondary" on:click=close_click>"关闭"</button>
                        <button type="button" id="import-error-primary" class="btn btn-primary" on:click=retry_click>{retry_label}</button>
                    </div>
                </section>
            </div>
        </div>
    }
}
