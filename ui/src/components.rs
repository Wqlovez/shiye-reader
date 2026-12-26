//! Presentational primitives: icons, covers/images and the block renderer.
//! Book content is always emitted through text nodes, never as HTML.

use crate::bridge;
use crate::state::*;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use reader_model::*;
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::spawn_local;

thread_local! {
    static COVER_URLS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

pub fn sniff_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

#[component]
pub fn Icon(name: &'static str, #[prop(default = 22)] size: u32) -> impl IntoView {
    let d = match name {
        "search" => "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16Zm10 2-4.35-4.35",
        "plus" => "M12 5v14M5 12h14",
        "back" => "m15 18-6-6 6-6",
        "more" => "M5 12h.01M12 12h.01M19 12h.01",
        "toc" => "M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01",
        "close" => "M6 6l12 12M18 6 6 18",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
        "book" => "M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5v14Zm0 0A2.5 2.5 0 0 0 6.5 22H20v-5",
        "image" => "M3 5h18v14H3zM3 16l5-5 4 4 3-3 6 6M16 8.5h.01",
        "check" => "m5 12 4.5 4.5L19 7",
        "external" => "M14 4h6v6M20 4l-9 9M10 5H5a1 1 0 0 0-1 1v13a1 1 0 0 0 1 1h13a1 1 0 0 0 1-1v-5",
        "return" => "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",
        "expand" => "M8 3H5a2 2 0 0 0-2 2v3M16 3h3a2 2 0 0 1 2 2v3M8 21H5a2 2 0 0 1-2-2v-3M16 21h3a2 2 0 0 0 2-2v-3",
        "collapse" => "M8 8H4M8 8V4M16 8h4M16 8V4M8 16H4M8 16v4M16 16h4M16 16v4",
        "refresh" => "M20 11a8 8 0 1 0 .5 4M20 4v7h-7",
        "info" => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20ZM12 11v6M12 7h.01",
        "arrow-down" => "M12 5v14M6 13l6 6 6-6",
        _ => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20ZM12 11v6M12 7h.01",
    };
    view! {
        <svg
            class="icon"
            width=size
            height=size
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
        >
            <path d=d />
        </svg>
    }
}

#[component]
pub fn Spinner(#[prop(default = "")] label: &'static str) -> impl IntoView {
    view! { <span class="spinner" role="status" aria-label=label></span> }
}

pub fn format_size(bytes: u64) -> String {
    let value = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} 字节")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", value / 1024.0)
    } else {
        format!("{:.1} MiB", value / (1024.0 * 1024.0))
    }
}

pub fn format_timestamp(ms: i64) -> String {
    let date = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!(
        "{}年{}月{}日",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    )
}

pub fn percent_text(progress: f64) -> String {
    let percent = (progress.clamp(0.0, 1.0) * 100.0).floor() as u32;
    format!("{percent}%")
}

pub fn cover_tone(id: &str) -> u8 {
    let mut hash: u32 = 2166136261;
    for byte in id.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    (hash % 6) as u8
}

fn generated_cover(format_label: &str, tone: u8) -> impl IntoView {
    let format_label = format_label.to_string();
    view! {
        <div class=format!("book-cover generated-cover tone-{tone}") aria-hidden="true">
            <span class="cover-rule"></span>
            <span class="cover-format">{format_label}</span>
            <span class="cover-leaf"></span>
        </div>
    }
}

/// Library cover thumbnail. Covers are cached per book revision for the app
/// lifetime so scrolling or searching never refetches unchanged covers.
#[component]
pub fn CoverArt(book: BookCard) -> impl IntoView {
    if !book.has_cover {
        let tone = cover_tone(&book.id);
        let format_label = book.format.label().to_string();
        return generated_cover(&format_label, tone).into_any();
    }
    let cache_key = format!("{}:{}", book.id, book.revision);
    let cached = COVER_URLS.with(|cache| cache.borrow().get(&cache_key).cloned());
    let url = RwSignal::new(cached);
    let failed = RwSignal::new(false);
    let tone = cover_tone(&book.id);
    let format_label = book.format.label().to_string();
    if url.get_untracked().is_none() {
        let book_id = book.id.clone();
        let key = cache_key.clone();
        Effect::new(move |_| {
            let book_id = book_id.clone();
            let key = key.clone();
            spawn_local(async move {
                match bridge::get_cover(&book_id).await {
                    Ok(bytes) if !bytes.is_empty() => {
                        let mime = sniff_mime(&bytes);
                        let object_url = bridge::make_blob_url(&bytes, mime);
                        COVER_URLS.with(|cache| {
                            cache.borrow_mut().insert(key.clone(), object_url.clone());
                        });
                        url.set(Some(object_url));
                    }
                    _ => failed.set(true),
                }
            });
        });
    }
    view! {
        {move || match url.get() {
            Some(object_url) => view! {
                <div class="book-cover">
                    <img src=object_url alt="封面" loading="lazy" decoding="async" draggable="false" />
                </div>
            }.into_any(),
            None if failed.get() => generated_cover(&format_label, tone).into_any(),
            None => generated_cover(&format_label, tone).into_any(),
        }}
    }
    .into_any()
}

fn image_button_style(width: Option<u32>, height: Option<u32>) -> String {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            format!("width: min(100%, {w}px); aspect-ratio: {w} / {h};")
        }
        _ => String::new(),
    }
}

fn placeholder(
    alt: String,
    note: &'static str,
    inline: bool,
    width: Option<u32>,
    height: Option<u32>,
    loading: bool,
    bindable: bool,
    allow_bind: bool,
    binding: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    resource_id: Option<String>,
) -> AnyView {
    let ctx = expect_context::<AppCtx>();
    let classes = format!(
        "image-placeholder {}",
        if inline {
            "inline-placeholder"
        } else {
            "block-placeholder"
        }
    );
    let size_style = if inline {
        String::new()
    } else {
        image_button_style(width, height)
    };
    let show_bind = bindable && allow_bind && !loading;
    let placeholder_label = format!("{alt}，{note}");
    let placeholder_alt = alt.clone();
    let placeholder_note = if loading {
        "正在加载图片…".to_string()
    } else {
        note.to_string()
    };
    let bind_click = move |ev: web_sys::MouseEvent| {
        ev.stop_propagation();
        if binding.get_untracked() {
            return;
        }
        let Some(resource_id) = resource_id.clone() else {
            return;
        };
        let Some(session_id) = ctx.reader_open.get_untracked().map(|open| open.session_id) else {
            return;
        };
        binding.set(true);
        error.set(None);
        spawn_local(async move {
            match bridge::bind_image(&session_id, &resource_id).await {
                Ok(Some(_)) => {
                    binding.set(false);
                    ctx.reader_image_version
                        .update(|value| *value = value.wrapping_add(1));
                    show_toast(ctx, "图片已添加");
                }
                Ok(None) => {
                    binding.set(false);
                }
                Err(error_value) => {
                    binding.set(false);
                    if error_value.code != ErrorCode::Cancelled {
                        let message = error_message(&error_value);
                        error.set(Some(message.clone()));
                        show_toast(ctx, message);
                    }
                }
            }
        });
    };
    view! {
        <div class=classes style=size_style role="group" aria-label=placeholder_label>
            <div class="image-placeholder-top">
                {if loading { view! { <Spinner label="正在加载图片" /> }.into_any() } else { view! { <Icon name="image" size=26 /> }.into_any() }}
            </div>
            <span class="image-placeholder-alt">{placeholder_alt}</span>
            <span class="image-placeholder-note">
                {placeholder_note}
            </span>
            {show_bind.then(|| view! {
                <button
                    type="button"
                    class="btn btn-secondary btn-small image-bind-button"
                    disabled=move || binding.get()
                    data-interactive="true"
                    on:click=bind_click
                >
                    {move || if binding.get() { "正在选择…" } else { "选择图片" }}
                </button>
            })}
        </div>
    }
    .into_any()
}

/// A validated local image shown from a session-scoped blob URL. Remote and
/// missing images stay inert placeholders; Markdown local slots can be bound.
#[component]
pub fn ReaderImage(
    resource_id: Option<String>,
    alt: String,
    width: Option<u32>,
    height: Option<u32>,
    bindable: bool,
    remote: bool,
    inline: bool,
) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let url = RwSignal::new(Option::<String>::None);
    let error = RwSignal::new(Option::<String>::None);
    let loading = RwSignal::new(resource_id.is_some() && !remote);
    let binding = RwSignal::new(false);
    let request_resource = resource_id.clone();
    Effect::new(move |_| {
        let _version = ctx.reader_image_version.get();
        let Some(resource_id) = request_resource.clone() else {
            loading.set(false);
            return;
        };
        let Some(session_id) = ctx.reader_open.get_untracked().map(|open| open.session_id) else {
            loading.set(false);
            return;
        };
        loading.set(true);
        error.set(None);
        spawn_local(async move {
            match bridge::get_image(&session_id, &resource_id, "reading").await {
                Ok(bytes) if !bytes.is_empty() => {
                    let mime = sniff_mime(&bytes);
                    let new_url = bridge::make_blob_url(&bytes, mime);
                    if let Some(old_url) = url.get_untracked() {
                        bridge::revoke_blob_url(&old_url);
                    }
                    url.set(Some(new_url));
                    error.set(None);
                }
                Ok(_) => {
                    url.set(None);
                    error.set(Some("图片暂时无法显示".into()));
                }
                Err(error_value) => {
                    url.set(None);
                    error.set(Some(error_message(&error_value)));
                }
            }
            loading.set(false);
        });
    });
    on_cleanup(move || {
        if let Some(old_url) = url.get_untracked() {
            bridge::revoke_blob_url(&old_url);
        }
    });

    let alt_for_img = alt.clone();
    let alt_for_placeholder = alt.clone();
    let button_style = if inline {
        String::new()
    } else {
        image_button_style(width, height)
    };

    if remote {
        return placeholder(
            alt_for_placeholder,
            "远程图片未加载",
            inline,
            width,
            height,
            false,
            false,
            false,
            binding,
            error,
            resource_id,
        );
    }
    if resource_id.is_none() {
        return placeholder(
            alt_for_placeholder,
            "图片暂时无法显示",
            inline,
            width,
            height,
            false,
            false,
            false,
            binding,
            error,
            resource_id,
        );
    }
    let has_resource = resource_id.is_some();
    view! {
        {move || {
            if let Some(object_url) = url.get() {
                let alt = alt_for_img.clone();
                let click_alt = alt.clone();
                let aria_label = format!("查看大图：{alt}");
                let alt_node = alt.clone();
                let image_url = object_url.clone();
                let click_url = object_url.clone();
                return view! {
                    <button
                        type="button"
                        class=if inline { "image-button inline-image-button" } else { "image-button" }
                        style=button_style.clone()
                        aria-label=aria_label
                        data-interactive="true"
                        on:click=move |ev| {
                            ev.stop_propagation();
                            ctx.reader_viewer.set(Some(ViewerImage { url: click_url.clone(), alt: click_alt.clone() }));
                        }
                    >
                        <img class="reader-image" src=image_url alt=alt_node loading="lazy" decoding="async" draggable="false" />
                    </button>
                }.into_any();
            }
            if loading.get() {
                return placeholder(
                    alt_for_placeholder.clone(),
                    "正在加载图片…",
                    inline,
                    width,
                    height,
                    true,
                    false,
                    false,
                    binding,
                    error,
                    resource_id.clone(),
                );
            }
            let allow_bind = bindable && error.with(|value| value.is_some());
            placeholder(
                alt_for_placeholder.clone(),
                "图片暂时无法显示",
                inline,
                width,
                height,
                false,
                has_resource && bindable,
                allow_bind,
                binding,
                error,
                resource_id.clone(),
            )
        }}
    }
    .into_any()
}

fn inline_class(style: &InlineStyle) -> String {
    let mut classes = String::from("inline");
    if style.bold {
        classes.push_str(" inline-bold");
    }
    if style.italic {
        classes.push_str(" inline-italic");
    }
    if style.underline {
        classes.push_str(" inline-underline");
    }
    if style.strike {
        classes.push_str(" inline-strike");
    }
    if style.code {
        classes.push_str(" inline-code");
    }
    if style.sup {
        classes.push_str(" inline-sup");
    }
    if style.sub {
        classes.push_str(" inline-sub");
    }
    classes
}

fn record_jump(ctx: AppCtx, target_id: String, record_return: bool, ev: &web_sys::MouseEvent) {
    ev.stop_propagation();
    ctx.reader_tools.set(false);
    ctx.reader_jump.set(Some(JumpRequest {
        id: next_id(ctx),
        target_id,
        record_return,
    }));
}

fn inline_units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn render_inlines_at(inlines: &[Inline], start_offset: usize) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let mut cursor = start_offset;
    let mut views: Vec<AnyView> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match inline {
            Inline::Text { text, style } => {
                let class = inline_class(style);
                views.push(
                    view! {
                        <span class=class data-offset=cursor.to_string()>{text.clone()}</span>
                    }
                    .into_any(),
                );
                cursor += inline_units(text);
            }
            Inline::Link {
                text,
                style,
                href,
                target_id,
            } => {
                let base_class = format!("inline-link {}", inline_class(style));
                let offset = cursor.to_string();
                cursor += inline_units(text);
                if let Some(target) = target_id.clone() {
                    let label = text.clone();
                    views.push(
                        view! {
                            <button
                                type="button"
                                class=base_class
                                data-offset=offset
                                title="在书内跳转"
                                on:click=move |ev| record_jump(ctx, target.clone(), true, &ev)
                            >
                                {label}
                            </button>
                        }
                        .into_any(),
                    );
                } else if let Some(url) = href.clone() {
                    let label = text.clone();
                    let aria_label = format!("复制外部链接：{label}");
                    let label_node = label.clone();
                    views.push(
                        view! {
                            <button
                                type="button"
                                class=format!("{base_class} external-link")
                                data-offset=offset
                                title="复制外部链接（不会自动打开）"
                                aria-label=aria_label
                                on:click=move |ev| {
                                    ev.stop_propagation();
                                    let url = url.clone();
                                    spawn_local(async move {
                                        if bridge::copy_text(&url).await {
                                            show_toast(ctx, "链接已复制");
                                        } else {
                                            show_toast(ctx, "无法复制链接");
                                        }
                                    });
                                }
                            >
                                {label_node}
                            </button>
                        }
                        .into_any(),
                    );
                } else {
                    views.push(
                        view! {
                            <span class=format!("{base_class} broken-link") data-offset=offset>
                                {text.clone()}
                            </span>
                        }
                        .into_any(),
                    );
                }
            }
            Inline::FootnoteRef { label, target_id } => {
                let offset = cursor.to_string();
                cursor += inline_units(label);
                if let Some(target) = target_id.clone() {
                    let label_text = label.clone();
                    let aria_label = format!("脚注 {label_text}");
                    let label_node = label_text.clone();
                    views.push(
                        view! {
                            <button
                                type="button"
                                class="footnote-ref"
                                data-offset=offset
                                aria-label=aria_label
                                on:click=move |ev| record_jump(ctx, target.clone(), true, &ev)
                            >
                                <sup>{label_node}</sup>
                            </button>
                        }
                        .into_any(),
                    );
                } else {
                    views.push(
                        view! {
                            <sup class="footnote-ref plain" data-offset=offset>{label.clone()}</sup>
                        }
                        .into_any(),
                    );
                }
            }
            Inline::Image {
                resource_id,
                alt,
                width,
                height,
                ref_key: _,
                remote,
                bindable,
            } => {
                let offset = cursor.to_string();
                cursor += 1;
                views.push(
                    view! {
                        <span class="inline-image" data-offset=offset>
                            <ReaderImage
                                resource_id=resource_id.clone()
                                alt=alt.clone()
                                width=*width
                                height=*height
                                bindable=*bindable
                                remote=*remote
                                inline=true
                            />
                        </span>
                    }
                    .into_any(),
                );
            }
        }
    }
    views.collect_view()
}

fn align_style(align: Option<ColumnAlign>) -> String {
    match align {
        Some(ColumnAlign::Left) => "text-align: left;".into(),
        Some(ColumnAlign::Center) => "text-align: center;".into(),
        Some(ColumnAlign::Right) => "text-align: right;".into(),
        _ => String::new(),
    }
}

fn table_offsets(
    header: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut cursor = 0usize;
    if !header.is_empty() {
        let mut row = Vec::with_capacity(header.len());
        for (index, cell) in header.iter().enumerate() {
            row.push(cursor);
            cursor += inline_units(&inlines_text(cell));
            if index + 1 < header.len() {
                cursor += 1; // tab
            }
        }
        if !rows.is_empty() {
            cursor += 1; // newline after the header row
        }
        let mut row_offsets = Vec::with_capacity(rows.len());
        for (row_index, cells) in rows.iter().enumerate() {
            let mut offsets = Vec::with_capacity(cells.len());
            for (col_index, cell) in cells.iter().enumerate() {
                offsets.push(cursor);
                cursor += inline_units(&inlines_text(cell));
                if col_index + 1 < cells.len() {
                    cursor += 1;
                }
            }
            if row_index + 1 < rows.len() {
                cursor += 1;
            }
            row_offsets.push(offsets);
        }
        return (row, row_offsets);
    }
    let mut row_offsets = Vec::with_capacity(rows.len());
    for (row_index, cells) in rows.iter().enumerate() {
        let mut offsets = Vec::with_capacity(cells.len());
        for (col_index, cell) in cells.iter().enumerate() {
            offsets.push(cursor);
            cursor += inline_units(&inlines_text(cell));
            if col_index + 1 < cells.len() {
                cursor += 1;
            }
        }
        if row_index + 1 < rows.len() {
            cursor += 1;
        }
        row_offsets.push(offsets);
    }
    (Vec::new(), row_offsets)
}

fn cell_align(align: &[ColumnAlign], index: usize) -> String {
    align_style(align.get(index).copied())
}

/// Renders one semantic block with stable `data-block` and `data-offset`
/// attributes used by the DOM anchor mapper.
#[component]
pub fn BlockView(block: Block) -> impl IntoView {
    let no = block.no;
    let continued = block.continuation;
    let block_align = block.text_align;
    let add_cont = if continued { " continued" } else { "" };
    match block.kind {
        BlockKind::Heading { level, inlines } => {
            let level = level.clamp(1, 6);
            let class = format!("block heading heading-h{level}{add_cont}");
            let style = align_style(block_align);
            let content = render_inlines_at(&inlines, 0);
            match level {
                1 => view! { <h1 class=class style=style data-block=no.to_string()>{content}</h1> }
                    .into_any(),
                2 => view! { <h2 class=class style=style data-block=no.to_string()>{content}</h2> }
                    .into_any(),
                3 => view! { <h3 class=class style=style data-block=no.to_string()>{content}</h3> }
                    .into_any(),
                4 => view! { <h4 class=class style=style data-block=no.to_string()>{content}</h4> }
                    .into_any(),
                5 => view! { <h5 class=class style=style data-block=no.to_string()>{content}</h5> }
                    .into_any(),
                _ => view! { <h6 class=class style=style data-block=no.to_string()>{content}</h6> }
                    .into_any(),
            }
        }
        BlockKind::Paragraph { inlines } => {
            let empty = inlines.is_empty();
            let class = format!(
                "block paragraph{}{}",
                add_cont,
                if empty { " empty-paragraph" } else { "" }
            );
            let style = align_style(block_align);
            let content = render_inlines_at(&inlines, 0);
            view! {
                <p class=class style=style data-block=no.to_string()>
                    {if empty { view! { <br /> }.into_any() } else { content.into_any() }}
                </p>
            }
            .into_any()
        }
        BlockKind::Quote { inlines } => {
            let class = format!("block quote{add_cont}");
            let style = align_style(block_align);
            let content = render_inlines_at(&inlines, 0);
            view! {
                <blockquote class=class style=style data-block=no.to_string()>
                    {content}
                </blockquote>
            }
            .into_any()
        }
        BlockKind::ListItem {
            ordered: _,
            depth,
            marker,
            inlines,
            checked,
        } => {
            let class = format!("block list-item{add_cont}");
            let mut style = format!("--depth: {depth};");
            let align = align_style(block_align);
            if !align.is_empty() {
                style.push_str(&align);
            }
            let content = render_inlines_at(&inlines, 0);
            view! {
                <div class=class style=style data-block=no.to_string()>
                    {if let Some(is_checked) = checked {
                        view! {
                            <span class=if is_checked { "task-box checked" } else { "task-box" } aria-hidden="true">
                                {if is_checked { view! { <Icon name="check" size=14 /> }.into_any() } else { ().into_any() }}
                            </span>
                        }.into_any()
                    } else if !marker.is_empty() {
                        view! { <span class="list-marker" aria-hidden="true">{marker}</span> }.into_any()
                    } else {
                        ().into_any()
                    }}
                    <div class="list-content">{content}</div>
                </div>
            }
            .into_any()
        }
        BlockKind::Code { language, text } => {
            let class = format!("block code-wrap{add_cont}");
            let lang = language.clone();
            let aria = language
                .as_deref()
                .map(|value| format!("{value} 代码，可横向滚动"))
                .unwrap_or_else(|| "代码，可横向滚动".to_string());
            view! {
                <div class=class data-block=no.to_string()>
                    {language.map(|lang| view! { <span class="code-lang" aria-hidden="true">{lang}</span> })}
                    <pre class="code-block" tabindex="0" aria-label=aria><code>{text}</code></pre>
                </div>
            }
            .into_any()
        }
        BlockKind::Table {
            align,
            header,
            rows,
        } => {
            let class = format!("block table-block{add_cont}");
            let (header_offsets, row_offsets) = table_offsets(&header, &rows);
            let align_cols = align.clone();
            let header_view = if header.is_empty() {
                ().into_any()
            } else {
                let cells = header
                    .iter()
                    .enumerate()
                    .map(|(index, cell)| {
                        let offset = header_offsets.get(index).copied().unwrap_or(0);
                        let align_attr = cell_align(&align_cols, index);
                        let content = render_inlines_at(cell, offset);
                        view! { <th scope="col" style=align_attr>{content}</th> }
                    })
                    .collect_view();
                view! { <thead><tr>{cells}</tr></thead> }.into_any()
            };
            let body_view = rows
                .iter()
                .enumerate()
                .map(|(row_index, row)| {
                    let cells = row
                        .iter()
                        .enumerate()
                        .map(|(col_index, cell)| {
                            let offset = row_offsets
                                .get(row_index)
                                .and_then(|items| items.get(col_index))
                                .copied()
                                .unwrap_or(0);
                            let align_attr = cell_align(&align_cols, col_index);
                            let content = render_inlines_at(cell, offset);
                            view! { <td style=align_attr>{content}</td> }
                        })
                        .collect_view();
                    view! { <tr>{cells}</tr> }
                })
                .collect_view();
            view! {
                <div class=class data-block=no.to_string()>
                    <div class="table-scroll" tabindex="0" role="region" aria-label="表格，可横向滚动">
                        <table>
                            {header_view}
                            <tbody>{body_view}</tbody>
                        </table>
                    </div>
                </div>
            }
            .into_any()
        }
        BlockKind::Image {
            resource_id,
            alt,
            width,
            height,
            ref_key: _,
            remote,
            bindable,
        } => {
            let class = format!("block image-block{add_cont}");
            view! {
                <figure class=class data-block=no.to_string()>
                    <ReaderImage
                        resource_id=resource_id
                        alt=alt
                        width=width
                        height=height
                        bindable=bindable
                        remote=remote
                        inline=false
                    />
                </figure>
            }
            .into_any()
        }
        BlockKind::ThematicBreak {} => {
            let class = format!("block thematic-break{add_cont}");
            view! {
                <div class=class data-block=no.to_string()>
                    <hr />
                </div>
            }
            .into_any()
        }
    }
}
