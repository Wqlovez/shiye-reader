use crate::image_support::{validate_image_bytes, IMAGE_MAX_COMPRESSED_BYTES};
use crate::text::split_by_utf16;
use crate::xml::{collapse_ws, parse_xml, XChild, XNode};
use percent_encoding::percent_decode_str;
use reader_model::*;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::ZipArchive;

const MAX_CONTAINER_ENTRIES: usize = 10_000;
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_XML_BYTES: usize = 8 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 128;
const MAX_TABLE_CHUNK_BYTES: usize = 40_000;
const MAX_EPUB_INLINE_UNITS: usize = 16_000;

#[derive(Debug, Clone)]
struct EntryMeta {
    index: usize,
    size: u64,
}

struct EpubArchive {
    archive: ZipArchive<File>,
    entries: HashMap<String, EntryMeta>,
    expanded: u64,
}

impl EpubArchive {
    fn open(path: &Path) -> ReaderResult<Self> {
        let file_size = std::fs::metadata(path)
            .map_err(|error| {
                ReaderError::new(ErrorCode::SourceUnavailable, "epub")
                    .with_detail(error.to_string())
            })?
            .len();
        if file_size == 0 {
            return Err(ReaderError::new(ErrorCode::EmptyContent, "epub").with_detail("空文件"));
        }
        if file_size > BookFormat::Epub.max_source_bytes() {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB source exceeds 200 MiB"));
        }
        let file = File::open(path).map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "epub").with_detail(error.to_string())
        })?;
        let mut archive = ZipArchive::new(file).map_err(|error| {
            ReaderError::new(ErrorCode::BrokenEpub, "epub")
                .with_detail(format!("无法打开 EPUB 容器：{error}"))
        })?;
        if archive.len() > MAX_CONTAINER_ENTRIES {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB 条目数超过 10000"));
        }
        let cd_start = archive.central_directory_start();
        // Remainder includes the central directory plus the small EOCD/comment.
        if file_size.saturating_sub(cd_start) > MAX_CENTRAL_DIRECTORY_BYTES + 70_000 {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB 中央目录超过 8 MiB"));
        }
        let mut entries: HashMap<String, EntryMeta> = HashMap::new();
        let mut declared_total: u64 = 0;
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(|error| {
                ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail(format!("EPUB 条目无法读取：{error}"))
            })?;
            let raw_name = entry.name().to_string();
            let is_dir = entry.is_dir();
            let Some(normalized) = validate_zip_path(&raw_name) else {
                return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail("EPUB 包含不安全的条目路径"));
            };
            if entry.encrypted() {
                return Err(ReaderError::new(ErrorCode::ProtectedContent, "epub")
                    .with_detail("EPUB 含加密 ZIP 条目"));
            }
            if let Some(mode) = entry.unix_mode() {
                let file_type = mode & 0o170000;
                if file_type == 0o120000 {
                    return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                        .with_detail("EPUB 不允许符号链接条目"));
                }
                if file_type != 0 && file_type != 0o100000 && file_type != 0o040000 {
                    return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                        .with_detail("EPUB 包含特殊文件条目"));
                }
            }
            if raw_name.len() > 4096 {
                return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                    .with_detail("EPUB 条目名过长"));
            }
            let size = entry.size();
            declared_total = declared_total.checked_add(size).ok_or_else(|| {
                ReaderError::new(ErrorCode::LimitExceeded, "epub").with_detail("EPUB 展开大小溢出")
            })?;
            if declared_total > MAX_EXPANDED_BYTES {
                return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                    .with_detail("EPUB 声明展开总量超过 512 MiB"));
            }
            if is_dir {
                continue;
            }
            if entries.contains_key(&normalized) {
                return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail("EPUB 包含重复条目路径"));
            }
            entries.insert(normalized, EntryMeta { index, size });
        }
        Ok(Self {
            archive,
            entries,
            expanded: 0,
        })
    }

    fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    fn declared_size(&self, name: &str) -> Option<u64> {
        self.entries.get(name).map(|entry| entry.size)
    }

    fn read(&mut self, name: &str, limit: usize) -> ReaderResult<Vec<u8>> {
        let Some(meta) = self.entries.get(name).cloned() else {
            return Err(
                ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB 缺少所需资源")
            );
        };
        if meta.size > limit as u64 {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB 单个资源超出大小限制"));
        }
        let mut entry = self.archive.by_index(meta.index).map_err(|error| {
            ReaderError::new(ErrorCode::BrokenEpub, "epub")
                .with_detail(format!("EPUB 条目无法解压：{error}"))
        })?;
        if entry.encrypted() {
            return Err(ReaderError::new(ErrorCode::ProtectedContent, "epub")
                .with_detail("EPUB 含加密 ZIP 条目"));
        }
        let mut bytes = Vec::with_capacity(meta.size as usize);
        entry
            .by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail(format!("EPUB 条目解压失败：{error}"))
            })?;
        if bytes.len() > limit {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB 单个资源解压后超出大小限制"));
        }
        self.expanded = self.expanded.saturating_add(bytes.len() as u64);
        if self.expanded > MAX_EXPANDED_BYTES {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("EPUB 实际展开总量超过 512 MiB"));
        }
        Ok(bytes)
    }

    fn read_xml(&mut self, name: &str) -> ReaderResult<XNode> {
        let bytes = self.read(name, MAX_XML_BYTES)?;
        parse_xml(&bytes, MAX_XML_DEPTH)
    }
}

fn validate_zip_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.contains('\0')
        || raw.contains('\\')
        || raw.starts_with('/')
    {
        return None;
    }
    let name = raw.trim_end_matches('/');
    if name.is_empty() {
        return None;
    }
    let mut clean_segments = 0usize;
    for (index, segment) in name.split('/').enumerate() {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        if index == 0 && segment.contains(':') {
            return None;
        }
        clean_segments += 1;
    }
    if clean_segments == 0 {
        return None;
    }
    Some(name.to_string())
}

fn percent_decode_path(value: &str) -> Option<String> {
    if value.contains('\\') || value.contains('\0') || value.starts_with('/') {
        return None;
    }
    if value.starts_with("//") {
        return None;
    }
    let first = value.split('/').next().unwrap_or(value);
    if first.contains(':') {
        return None;
    }
    let decoded = percent_decode_str(value).decode_utf8().ok()?.to_string();
    if decoded.contains('\0') || decoded.contains('\\') || decoded.starts_with('/') {
        return None;
    }
    Some(decoded)
}

/// Resolves a package-relative href against the containing document. Both
/// path and fragment are percent-decoded separately. Escaping the archive root
/// or using a URI scheme returns None.
fn resolve_href(base_file: &str, href: &str) -> Option<(String, Option<String>)> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    let (before_fragment, raw_fragment) = match href.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (href, None),
    };
    let path_part = before_fragment.split('?').next().unwrap_or(before_fragment);
    let (base_dir, path_decoded) = if path_part.is_empty() {
        (
            base_file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or(""),
            String::new(),
        )
    } else {
        if path_part.starts_with("//") || path_part.contains('\\') || path_part.contains('\0') {
            return None;
        }
        let first = path_part.split('/').next().unwrap_or(path_part);
        if first.contains(':') {
            return None;
        }
        let decoded = percent_decode_path(path_part)?;
        (
            base_file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or(""),
            decoded,
        )
    };
    if path_decoded.starts_with('/') {
        return None;
    }
    let mut stack: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir
            .split('/')
            .filter(|item| !item.is_empty())
            .collect()
    };
    for segment in path_decoded.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            value => stack.push(value),
        }
    }
    if stack.is_empty() {
        return None;
    }
    let path = stack.join("/");
    let fragment =
        raw_fragment.map(|fragment| percent_decode_str(fragment).decode_utf8_lossy().to_string());
    Some((path, fragment))
}

#[derive(Debug, Clone)]
struct ManifestItem {
    id: String,
    path: Option<String>,
    media_type: String,
    properties: Vec<String>,
    fallback: Option<String>,
}

#[derive(Debug, Clone)]
struct SpineRef {
    idref: String,
    linear: bool,
    properties: Vec<String>,
}

#[derive(Debug, Clone)]
struct SpineDoc {
    path: String,
    occurrence: u32,
    is_main: bool,
    spine_position: usize,
}

struct NavDraft {
    depth: u32,
    title: String,
    href: String,
    base_path: String,
}

#[derive(Debug, Clone)]
struct ImageResource {
    id: String,
    width: u32,
    height: u32,
}

struct ImageRegistry {
    resources: Vec<ParsedResource>,
    by_path: HashMap<String, Option<ImageResource>>,
    counter: u32,
}

impl ImageRegistry {
    fn new() -> Self {
        Self {
            resources: Vec::new(),
            by_path: HashMap::new(),
            counter: 0,
        }
    }
}

fn push_warning(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|existing| existing == message) {
        warnings.push(message.to_string());
    }
}

fn is_remote_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
}

fn ensure_image(
    archive: &mut EpubArchive,
    registry: &mut ImageRegistry,
    doc_path: &str,
    src: &str,
    warnings: &mut Vec<String>,
) -> Option<(ImageResource, String)> {
    let (path, _) = resolve_href(doc_path, src)?;
    if let Some(cached) = registry.by_path.get(&path) {
        return cached.clone().map(|resource| (resource, path));
    }
    let Some(size) = archive.declared_size(&path) else {
        registry.by_path.insert(path, None);
        push_warning(warnings, "EPUB 中部分图片缺失，已显示替代文字");
        return None;
    };
    if size > IMAGE_MAX_COMPRESSED_BYTES as u64 {
        registry.by_path.insert(path, None);
        push_warning(warnings, "EPUB 中部分图片超出大小限制，已显示替代文字");
        return None;
    }
    let Ok(bytes) = archive.read(&path, IMAGE_MAX_COMPRESSED_BYTES) else {
        registry.by_path.insert(path, None);
        push_warning(warnings, "EPUB 中部分图片无法读取，已显示替代文字");
        return None;
    };
    let Ok(meta) = validate_image_bytes(&bytes, IMAGE_MAX_COMPRESSED_BYTES) else {
        registry.by_path.insert(path, None);
        push_warning(
            warnings,
            "EPUB 中部分图片损坏或格式不受支持，已显示替代文字",
        );
        return None;
    };
    let id = format!("r{}", registry.counter);
    registry.counter += 1;
    registry.resources.push(ParsedResource {
        resource_id: id.clone(),
        kind: ResourceKind::Epub,
        ref_key: path.clone(),
        mime: Some(meta.mime),
        width: Some(meta.width),
        height: Some(meta.height),
        data: Some(bytes),
    });
    let resource = ImageResource {
        id,
        width: meta.width,
        height: meta.height,
    };
    registry
        .by_path
        .insert(path.clone(), Some(resource.clone()));
    Some((resource, path))
}

fn resolve_readable_item(
    idref: &str,
    manifest: &HashMap<String, ManifestItem>,
    archive: &EpubArchive,
) -> ReaderResult<Option<String>> {
    let mut current_id = idref.to_string();
    let mut visited = HashSet::new();
    for _ in 0..=manifest.len() {
        if !visited.insert(current_id.clone()) {
            return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                .with_detail("EPUB fallback 链存在循环"));
        }
        let Some(item) = manifest.get(&current_id) else {
            return Ok(None);
        };
        if matches!(
            item.media_type.as_str(),
            "application/xhtml+xml" | "text/html"
        ) {
            if let Some(path) = &item.path {
                if archive.contains(path) {
                    return Ok(Some(path.clone()));
                }
            }
        }
        let Some(fallback) = &item.fallback else {
            return Ok(None);
        };
        current_id = fallback.clone();
    }
    Err(ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB fallback 链过长"))
}

fn parse_nav_toc(root: &XNode) -> Vec<NavDraft> {
    let mut navs = Vec::new();
    root.collect_local("nav", &mut navs);
    if navs.is_empty() {
        return Vec::new();
    }
    let selected = navs
        .iter()
        .find(|nav| {
            nav.attr_tokens("type").iter().any(|token| *token == "toc")
                || nav.attr("role") == Some("doc-toc")
        })
        .copied()
        .unwrap_or(navs[0]);
    let Some(ol) = selected.elements().find(|node| node.name == "ol") else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    let mut seen = 0usize;
    collect_nav_ol(ol, 0, &mut drafts, &mut seen);
    drafts
}

fn collect_nav_ol(ol: &XNode, depth: u32, out: &mut Vec<NavDraft>, seen: &mut usize) {
    if depth > 16 || *seen > 5000 {
        return;
    }
    for li in ol.elements().filter(|node| node.name == "li") {
        *seen += 1;
        let mut label: Option<String> = None;
        let mut href: Option<String> = None;
        let mut nested: Option<&XNode> = None;
        for child in li.elements() {
            match child.name.as_str() {
                "a" => {
                    if href.is_none() {
                        label = Some(collapse_ws(&child.text()));
                        href = child.attr("href").map(str::to_string);
                    }
                }
                "span" => {
                    if label.is_none() && href.is_none() {
                        label = Some(collapse_ws(&child.text()));
                    }
                }
                "ol" => {
                    if nested.is_none() {
                        nested = Some(child);
                    }
                }
                _ => {}
            }
        }
        if let (Some(title), Some(href)) = (label, href) {
            if !title.is_empty() && !href.trim().is_empty() {
                out.push(NavDraft {
                    depth,
                    title: title.chars().take(200).collect(),
                    href,
                    base_path: String::new(),
                });
            }
        }
        if let Some(ol) = nested {
            collect_nav_ol(ol, depth + 1, out, seen);
        }
    }
}

fn parse_ncx_toc(root: &XNode) -> Vec<NavDraft> {
    let Some(nav_map) = root.find_first("navmap") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = 0usize;
    collect_nav_points(nav_map, 0, &mut out, &mut seen);
    out
}

fn collect_nav_points(parent: &XNode, depth: u32, out: &mut Vec<NavDraft>, seen: &mut usize) {
    if depth > 16 || *seen > 5000 {
        return;
    }
    for point in parent.elements().filter(|node| node.name == "navpoint") {
        *seen += 1;
        let label = point
            .elements()
            .find(|node| node.name == "navlabel")
            .and_then(|node| node.find_first("text"))
            .map(|node| collapse_ws(&node.text()))
            .unwrap_or_default();
        let href = point
            .elements()
            .find(|node| node.name == "content")
            .and_then(|node| node.attr("src"))
            .unwrap_or("")
            .to_string();
        if !label.is_empty() && !href.trim().is_empty() {
            out.push(NavDraft {
                depth,
                title: label.chars().take(200).collect(),
                href,
                base_path: String::new(),
            });
        }
        collect_nav_points(point, depth + 1, out, seen);
    }
}

#[derive(Clone, Default)]
struct Env {
    quote_depth: u32,
    list_depth: u32,
    pending_item: Option<PendingItem>,
    align: Option<ColumnAlign>,
}

#[derive(Clone)]
struct PendingItem {
    marker: String,
    ordered: bool,
    depth: u8,
    emitted: bool,
}

#[derive(Debug, Clone)]
struct HeadingLink {
    depth: u32,
    title: String,
    source_key: String,
    occurrence: u32,
    fragment: String,
}

struct DocParser<'a> {
    archive: &'a mut EpubArchive,
    images: &'a mut ImageRegistry,
    warnings: &'a mut Vec<String>,
    doc_path: &'a str,
    source_key: &'a str,
    occurrence: u32,
    base_no: u32,
    blocks: Vec<Block>,
    targets: Vec<TargetDraft>,
    anchor_names: HashSet<String>,
    headings: Vec<HeadingLink>,
    synthetic_anchor_counter: u32,
    first_image_path: Option<String>,
    doc_occurrence: &'a HashMap<String, u32>,
}

fn is_skipped_tag(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "head"
            | "title"
            | "meta"
            | "link"
            | "base"
            | "iframe"
            | "frame"
            | "frameset"
            | "object"
            | "embed"
            | "applet"
            | "form"
            | "input"
            | "button"
            | "select"
            | "textarea"
            | "option"
            | "optgroup"
            | "audio"
            | "video"
            | "canvas"
            | "map"
            | "area"
            | "template"
            | "noscript"
            | "svg"
            | "math"
            | "dialog"
    )
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "ul"
    )
}

fn parse_inline_style_attr(raw: &str) -> (InlineStyle, bool, bool, Option<ColumnAlign>) {
    let mut style = InlineStyle::default();
    let mut hidden = false;
    let mut preserve = false;
    let mut align = None;
    for declaration in raw.split(';') {
        let Some((prop, value)) = declaration.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        match prop.as_str() {
            "font-weight" => {
                if value == "bold"
                    || value == "bolder"
                    || value.parse::<u32>().map(|v| v >= 600).unwrap_or(false)
                {
                    style.bold = true;
                }
            }
            "font-style" => {
                if value == "italic" || value == "oblique" {
                    style.italic = true;
                }
            }
            "text-decoration" | "text-decoration-line" => {
                if value.contains("underline") {
                    style.underline = true;
                }
                if value.contains("line-through") {
                    style.strike = true;
                }
            }
            "display" => {
                if value == "none" {
                    hidden = true;
                }
            }
            "visibility" => {
                if value == "hidden" || value == "collapse" {
                    hidden = true;
                }
            }
            "white-space" => {
                if matches!(value.as_str(), "pre" | "pre-wrap" | "break-spaces") {
                    preserve = true;
                }
            }
            "text-align" => {
                align = match value.as_str() {
                    "left" | "start" => Some(ColumnAlign::Left),
                    "center" => Some(ColumnAlign::Center),
                    "right" | "end" => Some(ColumnAlign::Right),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    (style, hidden, preserve, align)
}

fn block_alignment(node: &XNode) -> Option<ColumnAlign> {
    if let Some(align) = node.attr("align") {
        return match align.trim().to_ascii_lowercase().as_str() {
            "left" => Some(ColumnAlign::Left),
            "center" => Some(ColumnAlign::Center),
            "right" => Some(ColumnAlign::Right),
            _ => None,
        };
    }
    let raw = node.attr("style").unwrap_or("");
    parse_inline_style_attr(raw).3
}

fn collect_ids(node: &XNode, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if let Some(id) = node.attr("id") {
        let id = id.trim();
        if !id.is_empty() && id.len() <= 256 && !id.contains('\0') {
            out.push(id.to_string());
        }
    }
    if node.name == "a" {
        if let Some(name) = node.attr("name") {
            let name = name.trim();
            if !name.is_empty() && name.len() <= 256 && !name.contains('\0') {
                out.push(name.to_string());
            }
        }
    }
    for child in node.elements() {
        collect_ids(child, out, limit);
    }
}

fn collapse_html_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() || ch == '\u{00A0}' {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn last_text_ends_with_space(inlines: &[Inline]) -> bool {
    inlines
        .last()
        .map(|inline| {
            let text = inline.plain_text();
            text.chars()
                .last()
                .map(char::is_whitespace)
                .unwrap_or(false)
        })
        .unwrap_or(true)
}

fn trim_inlines_edges(inlines: &mut Vec<Inline>) {
    // Leading whitespace
    loop {
        match inlines.first_mut() {
            Some(Inline::Text { text, .. }) | Some(Inline::Link { text, .. }) => {
                let trimmed = text.trim_start();
                if trimmed.len() != text.len() {
                    *text = trimmed.to_string();
                }
                if text.is_empty() {
                    inlines.remove(0);
                    continue;
                }
            }
            _ => {}
        }
        break;
    }
    // Trailing whitespace
    loop {
        match inlines.last_mut() {
            Some(Inline::Text { text, .. }) | Some(Inline::Link { text, .. }) => {
                let trimmed_len = text.trim_end().len();
                text.truncate(trimmed_len);
                if text.is_empty() {
                    inlines.pop();
                    continue;
                }
            }
            _ => {}
        }
        break;
    }
}

impl<'a> DocParser<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        archive: &'a mut EpubArchive,
        images: &'a mut ImageRegistry,
        warnings: &'a mut Vec<String>,
        doc_path: &'a str,
        occurrence: u32,
        base_no: u32,
        doc_occurrence: &'a HashMap<String, u32>,
    ) -> Self {
        Self {
            archive,
            images,
            warnings,
            doc_path,
            source_key: doc_path,
            occurrence,
            base_no,
            blocks: Vec::new(),
            targets: Vec::new(),
            anchor_names: HashSet::new(),
            headings: Vec::new(),
            synthetic_anchor_counter: 0,
            first_image_path: None,
            doc_occurrence,
        }
    }

    fn register_anchor(&mut self, fragment: &str, block_no: u32) -> bool {
        if fragment.len() > 256 || fragment.contains('\0') {
            return false;
        }
        if self.anchor_names.insert(fragment.to_string()) {
            self.targets.push(TargetDraft {
                source_key: self.source_key.to_string(),
                occurrence: self.occurrence,
                fragment: fragment.to_string(),
                block_no,
                offset_utf16: 0,
            });
            true
        } else {
            false
        }
    }

    fn add_anchors_for_subtree(&mut self, node: &XNode, block_no: u32) {
        let mut ids = Vec::new();
        collect_ids(node, &mut ids, 512);
        for id in ids {
            self.register_anchor(&id, block_no);
        }
    }

    fn own_anchor_names(node: &XNode) -> Vec<String> {
        let mut values = Vec::new();
        if let Some(id) = node.attr("id") {
            let id = id.trim();
            if !id.is_empty() && id.len() <= 256 {
                values.push(id.to_string());
            }
        }
        if node.name == "a" {
            if let Some(name) = node.attr("name") {
                let name = name.trim();
                if !name.is_empty() && name.len() <= 256 {
                    values.push(name.to_string());
                }
            }
        }
        values
    }

    fn push_block_internal(&mut self, mut block: Block) -> u32 {
        let no = self.base_no + self.blocks.len() as u32;
        block.no = no;
        self.blocks.push(block);
        no
    }

    fn next_synthetic_anchor(&mut self) -> String {
        loop {
            let candidate = format!("sec-{}", self.synthetic_anchor_counter);
            self.synthetic_anchor_counter += 1;
            if !self.anchor_names.contains(&candidate) {
                return candidate;
            }
        }
    }

    fn should_skip_element(node: &XNode) -> bool {
        if is_skipped_tag(&node.name) {
            return true;
        }
        let raw_style = node.attr("style").unwrap_or("");
        parse_inline_style_attr(raw_style).1
    }

    fn append_text(&self, out: &mut Vec<Inline>, raw: &str, style: InlineStyle, preserve: bool) {
        let mut text = if preserve {
            raw.to_string()
        } else {
            collapse_html_ws(raw)
        };
        if text.is_empty() {
            return;
        }
        if out.is_empty() || last_text_ends_with_space(out) {
            text = text.trim_start().to_string();
        }
        if text.is_empty() {
            return;
        }
        push_text(out, &text, style);
    }

    fn collect_inline_nodes(
        &mut self,
        children: &[XChild],
        out: &mut Vec<Inline>,
        style: InlineStyle,
        preserve: bool,
    ) {
        for child in children {
            match child {
                XChild::Text(text) => self.append_text(out, text, style, preserve),
                XChild::Element(element) => {
                    if Self::should_skip_element(element) {
                        continue;
                    }
                    self.collect_inline_element(element, out, style, preserve);
                }
            }
        }
    }

    fn collect_inline_element(
        &mut self,
        node: &XNode,
        out: &mut Vec<Inline>,
        style: InlineStyle,
        preserve: bool,
    ) {
        let name = node.name.as_str();
        if is_skipped_tag(name) {
            return;
        }
        let raw_style = node.attr("style").unwrap_or("");
        let (patch, hidden, style_preserve, _) = parse_inline_style_attr(raw_style);
        if hidden {
            return;
        }
        let mut next_style = style;
        next_style.merge(patch);
        let preserve = preserve || style_preserve;
        match name {
            "br" => {
                push_text(out, "\n", style);
            }
            "img" => {
                if let Some(inline) = self.make_image(node) {
                    if !matches!(inline, Inline::Image { remote: true, .. }) && out.is_empty() {
                        // no-op; images do not carry text whitespace
                    }
                    out.push(inline);
                }
            }
            "rt" | "rp" => {}
            "ruby" => {
                for child in &node.children {
                    match child {
                        XChild::Text(text) => self.append_text(out, text, next_style, preserve),
                        XChild::Element(element) => {
                            if element.name == "rt" || element.name == "rp" {
                                continue;
                            }
                            if Self::should_skip_element(element) {
                                continue;
                            }
                            self.collect_inline_element(element, out, next_style, preserve);
                        }
                    }
                }
            }
            "a" => self.collect_link(node, out, next_style, preserve),
            "strong" | "b" => {
                next_style.bold = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "em" | "i" | "cite" | "var" | "dfn" => {
                next_style.italic = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "u" | "ins" => {
                next_style.underline = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "s" | "strike" | "del" => {
                next_style.strike = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "code" | "kbd" | "samp" | "tt" => {
                next_style.code = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "sup" => {
                next_style.sup = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            "sub" => {
                next_style.sub = true;
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
            _ => {
                self.collect_inline_nodes(&node.children, out, next_style, preserve);
            }
        }
    }

    fn canonical_link_href(&self, raw_href: &str) -> Option<String> {
        let href = raw_href.trim();
        if href.is_empty() {
            return None;
        }
        let lower = href.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:")
        {
            return Some(href.to_string());
        }
        if let Some((scheme, _)) = href.split_once(':') {
            if scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
            {
                return None;
            }
        }
        let (path, fragment) = resolve_href(self.doc_path, href)?;
        let occurrence = *self.doc_occurrence.get(&path)?;
        Some(format!(
            "reader-target:{}",
            target_ref_key(&path, occurrence, fragment.as_deref().unwrap_or(""))
        ))
    }

    fn collect_link(
        &mut self,
        node: &XNode,
        out: &mut Vec<Inline>,
        style: InlineStyle,
        preserve: bool,
    ) {
        let mut inner = Vec::new();
        self.collect_inline_nodes(&node.children, &mut inner, style, preserve);
        if inner.is_empty() {
            return;
        }
        let href_attr = node.attr("href").unwrap_or("").trim();
        let canonical = self.canonical_link_href(href_attr);
        if let Some(href) = canonical {
            let mut text = String::new();
            let mut link_style = InlineStyle::default();
            for inline in &inner {
                match inline {
                    Inline::Text { text: t, style } => {
                        text.push_str(t);
                        link_style.merge(*style);
                    }
                    Inline::Link { text: t, style, .. } => {
                        text.push_str(t);
                        link_style.merge(*style);
                    }
                    Inline::FootnoteRef { label, .. } => text.push_str(label),
                    Inline::Image { alt, .. } => text.push_str(alt),
                }
            }
            if out.is_empty() || last_text_ends_with_space(out) {
                text = text.trim_start().to_string();
            }
            if text.is_empty() {
                return;
            }
            out.push(Inline::Link {
                text,
                style: link_style,
                href: Some(href),
                target_id: None,
            });
        } else {
            merge_inlines(out, inner);
        }
    }

    fn make_image(&mut self, node: &XNode) -> Option<Inline> {
        let src = node.attr("src")?.trim();
        let alt = node.attr("alt").unwrap_or("").trim().to_string();
        let alt = if alt.is_empty() {
            "图片".to_string()
        } else {
            alt
        };
        if is_remote_url(src) {
            return Some(Inline::Image {
                resource_id: None,
                alt,
                width: None,
                height: None,
                ref_key: None,
                remote: true,
                bindable: false,
            });
        }
        if let Some((resource, path)) =
            ensure_image(self.archive, self.images, self.doc_path, src, self.warnings)
        {
            if self.first_image_path.is_none() {
                self.first_image_path = Some(path);
            }
            return Some(Inline::Image {
                resource_id: Some(resource.id),
                alt,
                width: Some(resource.width),
                height: Some(resource.height),
                ref_key: None,
                remote: false,
                bindable: false,
            });
        }
        Some(Inline::Image {
            resource_id: None,
            alt,
            width: None,
            height: None,
            ref_key: None,
            remote: false,
            bindable: false,
        })
    }

    fn flush_inlines(&mut self, buffer: &mut Vec<Inline>, env: &mut Env) {
        trim_inlines_edges(buffer);
        if buffer.is_empty() {
            return;
        }
        // A paragraph consisting only of one image becomes a semantic image
        // block, matching the Markdown adapter and the UI's renderer.
        if buffer.len() == 1
            && matches!(buffer[0], Inline::Image { .. })
            && env.pending_item.is_none()
        {
            let Inline::Image {
                resource_id,
                alt,
                width,
                height,
                ref_key,
                remote,
                bindable,
            } = buffer.remove(0)
            else {
                return;
            };
            let mut block = Block::new(
                self.base_no + self.blocks.len() as u32,
                BlockKind::Image {
                    resource_id,
                    alt,
                    width,
                    height,
                    ref_key,
                    remote,
                    bindable,
                },
            );
            block.text_align = env.align;
            self.push_block_internal(block);
            return;
        }
        let inlines = std::mem::take(buffer);
        self.emit_paragraph_pieces(inlines, env);
    }

    fn emit_paragraph_pieces(&mut self, inlines: Vec<Inline>, env: &mut Env) {
        let units = inlines_units(&inlines) as usize;
        let pieces: Vec<(String, bool)> = if units > MAX_EPUB_INLINE_UNITS {
            split_by_utf16(&inlines_text(&inlines), MAX_EPUB_INLINE_UNITS)
        } else {
            vec![(String::new(), false)]
        };
        for (index, (text, _)) in pieces.into_iter().enumerate() {
            let piece_inlines = if units > MAX_EPUB_INLINE_UNITS {
                vec![Inline::text(text)]
            } else {
                inlines.clone()
            };
            let mut block = if let Some(item) = env.pending_item.as_mut() {
                let marker = if !item.emitted {
                    item.emitted = true;
                    item.marker.clone()
                } else {
                    String::new()
                };
                Block::new(
                    self.base_no + self.blocks.len() as u32,
                    BlockKind::ListItem {
                        ordered: item.ordered,
                        depth: item.depth,
                        marker,
                        inlines: piece_inlines,
                        checked: None,
                    },
                )
            } else if env.quote_depth > 0 {
                Block::new(
                    self.base_no + self.blocks.len() as u32,
                    BlockKind::Quote {
                        inlines: piece_inlines,
                    },
                )
            } else {
                Block::new(
                    self.base_no + self.blocks.len() as u32,
                    BlockKind::Paragraph {
                        inlines: piece_inlines,
                    },
                )
            };
            block.continuation = index > 0;
            block.text_align = env.align;
            self.push_block_internal(block);
        }
    }

    fn walk_mixed(&mut self, children: &[XChild], env: &mut Env) {
        let mut buffer: Vec<Inline> = Vec::new();
        for child in children {
            match child {
                XChild::Text(text) => {
                    self.append_text(&mut buffer, text, InlineStyle::default(), false);
                }
                XChild::Element(node) => {
                    if Self::should_skip_element(node) {
                        continue;
                    }
                    if is_block_tag(&node.name) {
                        self.flush_inlines(&mut buffer, env);
                        self.handle_block(node, env);
                    } else {
                        self.collect_inline_element(
                            node,
                            &mut buffer,
                            InlineStyle::default(),
                            false,
                        );
                    }
                }
            }
        }
        self.flush_inlines(&mut buffer, env);
    }

    fn attach_own_anchors(&mut self, node: &XNode, first_block_no: u32) {
        for anchor in Self::own_anchor_names(node) {
            self.register_anchor(&anchor, first_block_no);
        }
    }

    fn handle_leaf_anchors(&mut self, node: &XNode, start_len: usize) {
        if self.blocks.len() > start_len {
            let block_no = self.blocks[start_len].no;
            self.add_anchors_for_subtree(node, block_no);
        }
    }

    fn handle_block(&mut self, node: &XNode, env: &mut Env) {
        let name = node.name.as_str();
        if is_skipped_tag(name) {
            return;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.handle_heading(node, env),
            "p" => self.handle_paragraph(node, env),
            "pre" => self.handle_pre(node, env),
            "table" => self.handle_table(node, env),
            "hr" => {
                let start_len = self.blocks.len();
                let mut block = Block::new(
                    self.base_no + self.blocks.len() as u32,
                    BlockKind::ThematicBreak {},
                );
                block.text_align = env.align;
                self.push_block_internal(block);
                self.handle_leaf_anchors(node, start_len);
            }
            "ul" | "ol" | "menu" => self.handle_list(node, env),
            "nav" => {}
            "blockquote" => self.handle_container(node, env, 1),
            "center" => {
                let saved = env.align;
                env.align = Some(ColumnAlign::Center);
                self.handle_container(node, env, 0);
                env.align = saved;
            }
            "figcaption" | "caption" | "dt" | "dd" | "summary" => {
                let start_len = self.blocks.len();
                let saved = env.align;
                if let Some(align) = block_alignment(node) {
                    env.align = Some(align);
                }
                let mut buffer = Vec::new();
                self.collect_inline_nodes(
                    &node.children,
                    &mut buffer,
                    InlineStyle::default(),
                    false,
                );
                self.flush_inlines(&mut buffer, env);
                env.align = saved;
                self.handle_leaf_anchors(node, start_len);
            }
            "li" => self.handle_container(node, env, 0),
            _ => self.handle_container(node, env, 0),
        }
    }

    fn handle_paragraph(&mut self, node: &XNode, env: &mut Env) {
        let start_len = self.blocks.len();
        let saved = env.align;
        if let Some(align) = block_alignment(node) {
            env.align = Some(align);
        }
        let mut buffer = Vec::new();
        self.collect_inline_nodes(&node.children, &mut buffer, InlineStyle::default(), false);
        self.flush_inlines(&mut buffer, env);
        env.align = saved;
        self.handle_leaf_anchors(node, start_len);
    }

    fn handle_heading(&mut self, node: &XNode, env: &mut Env) {
        let Some(level) = node
            .name
            .strip_prefix('h')
            .and_then(|value| value.parse::<u8>().ok())
        else {
            return;
        };
        if !(1..=6).contains(&level) {
            return;
        }
        let start_len = self.blocks.len();
        let mut buffer = Vec::new();
        self.collect_inline_nodes(&node.children, &mut buffer, InlineStyle::default(), false);
        trim_inlines_edges(&mut buffer);
        let title = inlines_text(&buffer).trim().to_string();
        if title.is_empty() {
            return;
        }
        let mut block = Block::new(
            self.base_no + self.blocks.len() as u32,
            BlockKind::Heading {
                level,
                inlines: buffer,
            },
        );
        block.text_align = block_alignment(node).or(env.align);
        let block_no = self.push_block_internal(block);
        let _ = start_len;
        // Synthetic heading anchors make the fallback table of contents
        // deterministic even when the publisher omitted id attributes.
        let synthetic = self.next_synthetic_anchor();
        self.register_anchor(&synthetic, block_no);
        self.add_anchors_for_subtree(node, block_no);
        self.headings.push(HeadingLink {
            depth: level.saturating_sub(1) as u32,
            title: title.chars().take(200).collect(),
            source_key: self.source_key.to_string(),
            occurrence: self.occurrence,
            fragment: synthetic,
        });
    }

    fn handle_container(&mut self, node: &XNode, env: &mut Env, quote_delta: u32) {
        let start_len = self.blocks.len();
        let saved_align = env.align;
        let saved_quote = env.quote_depth;
        if let Some(align) = block_alignment(node) {
            env.align = Some(align);
        }
        env.quote_depth = env.quote_depth.saturating_add(quote_delta);
        self.walk_mixed(&node.children, env);
        env.quote_depth = saved_quote;
        env.align = saved_align;
        if self.blocks.len() > start_len {
            let block_no = self.blocks[start_len].no;
            self.attach_own_anchors(node, block_no);
        }
    }

    fn handle_list(&mut self, node: &XNode, env: &mut Env) {
        let ordered = node.name == "ol";
        let start = node
            .attr("start")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(1);
        let saved_align = env.align;
        if let Some(align) = block_alignment(node) {
            env.align = Some(align);
        }
        let start_len = self.blocks.len();
        let own = Self::own_anchor_names(node);
        let mut index = 0u64;
        let saved_list_depth = env.list_depth;
        for child in node.elements() {
            if child.name == "li" {
                let marker = if ordered {
                    format!("{}.", start.saturating_add(index))
                } else {
                    "•".to_string()
                };
                self.handle_list_item(child, ordered, marker, env.list_depth as u8, env);
                index += 1;
            } else if child.name == "ul" || child.name == "ol" || child.name == "menu" {
                self.handle_list(child, env);
            } else if !is_skipped_tag(&child.name) {
                let mut buffer = Vec::new();
                self.collect_inline_nodes(
                    std::slice::from_ref(&XChild::Element(child.clone())),
                    &mut buffer,
                    InlineStyle::default(),
                    false,
                );
                self.flush_inlines(&mut buffer, env);
            }
        }
        env.list_depth = saved_list_depth;
        env.align = saved_align;
        if self.blocks.len() > start_len {
            let block_no = self.blocks[start_len].no;
            for anchor in own {
                self.register_anchor(&anchor, block_no);
            }
        }
    }

    fn handle_list_item(
        &mut self,
        node: &XNode,
        ordered: bool,
        marker: String,
        depth: u8,
        env: &mut Env,
    ) {
        let start_len = self.blocks.len();
        let own = Self::own_anchor_names(node);
        let saved_item = env.pending_item.take();
        let saved_list_depth = env.list_depth;
        env.pending_item = Some(PendingItem {
            marker,
            ordered,
            depth,
            emitted: false,
        });
        env.list_depth = depth as u32 + 1;
        self.walk_mixed(&node.children, env);
        env.list_depth = saved_list_depth;
        env.pending_item = saved_item;
        if self.blocks.len() > start_len {
            let block_no = self.blocks[start_len].no;
            for anchor in own {
                self.register_anchor(&anchor, block_no);
            }
        }
    }

    fn handle_pre(&mut self, node: &XNode, env: &mut Env) {
        let start_len = self.blocks.len();
        let mut text = String::new();
        collect_code_text(node, &mut text, true);
        if text.starts_with('\n') {
            text.remove(0);
        }
        if text.ends_with('\n') {
            text.pop();
        }
        let language = node
            .find_first("code")
            .and_then(|code| code.attr("class"))
            .or_else(|| node.attr("class"))
            .and_then(|class| {
                class.split_whitespace().find_map(|token| {
                    token
                        .strip_prefix("language-")
                        .or_else(|| token.strip_prefix("lang-"))
                })
            })
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(32).collect::<String>());
        let pieces = split_code_text(&text, 16_000);
        for (index, piece) in pieces.into_iter().enumerate() {
            let mut block = Block::new(
                self.base_no + self.blocks.len() as u32,
                BlockKind::Code {
                    language: if index == 0 { language.clone() } else { None },
                    text: piece,
                },
            );
            block.continuation = index > 0;
            block.text_align = env.align;
            self.push_block_internal(block);
        }
        self.handle_leaf_anchors(node, start_len);
    }

    fn handle_table(&mut self, node: &XNode, env: &mut Env) {
        let start_len = self.blocks.len();
        let mut rows_nodes = Vec::new();
        collect_table_rows(node, &mut rows_nodes);
        let mut header: Vec<Vec<Inline>> = Vec::new();
        let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
        let mut cell_aligns: Vec<Option<ColumnAlign>> = Vec::new();
        for (row_index, row) in rows_nodes.iter().enumerate() {
            let cells: Vec<&XNode> = row
                .elements()
                .filter(|child| child.name == "td" || child.name == "th")
                .collect();
            if cells.is_empty() {
                continue;
            }
            let all_th = cells.iter().all(|cell| cell.name == "th");
            let is_header_row = row_index == 0 && all_th;
            let mut row_cells: Vec<Vec<Inline>> = Vec::with_capacity(cells.len());
            for (col, cell) in cells.iter().enumerate() {
                let mut inlines = Vec::new();
                self.collect_inline_nodes(
                    &cell.children,
                    &mut inlines,
                    InlineStyle::default(),
                    false,
                );
                trim_inlines_edges(&mut inlines);
                row_cells.push(inlines);
                let align = block_alignment(cell);
                if col >= cell_aligns.len() {
                    cell_aligns.resize(col + 1, None);
                }
                if cell_aligns[col].is_none() && align.is_some() {
                    cell_aligns[col] = align;
                }
            }
            if is_header_row {
                header = row_cells;
            } else {
                rows.push(row_cells);
            }
        }
        if header.is_empty() && rows.is_empty() {
            return;
        }
        // A caption is regular readable content; emit it before the grid.
        if let Some(caption) = node.elements().find(|child| child.name == "caption") {
            let mut buffer = Vec::new();
            self.collect_inline_nodes(
                &caption.children,
                &mut buffer,
                InlineStyle::default(),
                false,
            );
            self.flush_inlines(&mut buffer, env);
        }
        let align: Vec<ColumnAlign> = cell_aligns
            .into_iter()
            .map(|value| value.unwrap_or(ColumnAlign::None))
            .collect();
        let max_cols = std::iter::once(header.len())
            .chain(rows.iter().map(Vec::len))
            .max()
            .unwrap_or(0);
        let mut align_vec = align;
        align_vec.resize(max_cols, ColumnAlign::None);
        let header_size = serde_json::to_string(&header).map(|v| v.len()).unwrap_or(0);
        let mut chunks: Vec<Vec<Vec<Vec<Inline>>>> = Vec::new();
        let mut current: Vec<Vec<Vec<Inline>>> = Vec::new();
        let mut current_size = header_size + 256;
        for row in rows {
            let row_size = serde_json::to_string(&row)
                .map(|item| item.len())
                .unwrap_or(0);
            if !current.is_empty() && current_size + row_size > MAX_TABLE_CHUNK_BYTES {
                chunks.push(std::mem::take(&mut current));
                current_size = header_size + 256;
            }
            current.push(row);
            current_size += row_size;
        }
        if !current.is_empty() || chunks.is_empty() {
            chunks.push(current);
        }
        for (index, chunk_rows) in chunks.into_iter().enumerate() {
            let mut block = Block::new(
                self.base_no + self.blocks.len() as u32,
                BlockKind::Table {
                    align: align_vec.clone(),
                    header: header.clone(),
                    rows: chunk_rows,
                },
            );
            block.continuation = index > 0;
            block.text_align = env.align;
            self.push_block_internal(block);
        }
        self.handle_leaf_anchors(node, start_len);
    }
}

fn merge_inlines(out: &mut Vec<Inline>, mut inner: Vec<Inline>) {
    if inner.is_empty() {
        return;
    }
    if out.is_empty() || last_text_ends_with_space(out) {
        if let Some(Inline::Text { text, .. }) | Some(Inline::Link { text, .. }) = inner.first_mut()
        {
            *text = text.trim_start().to_string();
            if text.is_empty() {
                inner.remove(0);
            }
        }
    }
    out.extend(inner);
}

fn collect_code_text(node: &XNode, out: &mut String, is_root: bool) {
    for child in &node.children {
        match child {
            XChild::Text(text) => out.push_str(text),
            XChild::Element(element) => match element.name.as_str() {
                "br" => out.push('\n'),
                "script" | "style" | "rt" | "rp" => {}
                _ => collect_code_text(element, out, false),
            },
        }
    }
    let _ = is_root;
}

fn split_code_text(text: &str, max_units: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut current_units = 0usize;
    for line in text.split_inclusive('\n') {
        let line_units = line.encode_utf16().count();
        if line_units > max_units {
            if !current.is_empty() {
                pieces.push(std::mem::take(&mut current));
                current_units = 0;
            }
            for (piece, _) in split_by_utf16(line, max_units) {
                pieces.push(piece);
            }
            continue;
        }
        if current_units > 0 && current_units + line_units > max_units {
            pieces.push(std::mem::take(&mut current));
            current_units = 0;
        }
        current.push_str(line);
        current_units += line_units;
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    if pieces.is_empty() {
        pieces.push(text.to_string());
    }
    pieces
}

fn collect_table_rows<'a>(node: &'a XNode, rows: &mut Vec<&'a XNode>) {
    for child in node.elements() {
        match child.name.as_str() {
            "tr" => rows.push(child),
            "thead" | "tbody" | "tfoot" => collect_table_rows(child, rows),
            _ => {}
        }
    }
}

fn resolve_links_in_source(
    blocks: &mut [Block],
    source_ordinal: &HashMap<(String, u32), usize>,
    target_set: &HashSet<(String, u32, String)>,
) {
    let resolve = |key: &str| -> Option<String> {
        let (occurrence, path, fragment) = parse_target_ref_key(key)?;
        let occurrence = occurrence;
        let source_index = *source_ordinal.get(&(path.to_string(), occurrence))?;
        let source_id = source_index + 1;
        if target_set.contains(&(path.to_string(), occurrence, fragment.to_string())) {
            Some(format!("{source_id}:{fragment}"))
        } else if target_set.contains(&(path.to_string(), occurrence, String::new())) {
            Some(format!("{source_id}:"))
        } else {
            None
        }
    };
    resolve_link_refs(blocks, resolve);
}

pub fn parse_epub(
    path: &Path,
    _options: &ParseOptions,
    cancel: &AtomicBool,
    display_name: &str,
) -> ReaderResult<ParsedBook> {
    let mut archive = EpubArchive::open(path)?;
    let mut warnings: Vec<String> = Vec::new();

    // 1. Container checks.
    if !archive.contains("mimetype") {
        return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
            .with_detail("缺少 EPUB mimetype 容器声明"));
    }
    let mimetype = archive.read("mimetype", 128).map_err(|_| {
        ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB mimetype 无法读取")
    })?;
    if String::from_utf8_lossy(&mimetype).trim() != "application/epub+zip" {
        return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
            .with_detail("mimetype 不是 application/epub+zip"));
    }
    if !archive.contains("META-INF/container.xml") {
        return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
            .with_detail("缺少 META-INF/container.xml"));
    }
    let container = archive.read_xml("META-INF/container.xml")?;
    let mut rootfiles = Vec::new();
    container.collect_local("rootfile", &mut rootfiles);
    let chosen_rootfile = rootfiles
        .iter()
        .find(|node| {
            node.attr("media-type")
                .map(|value| value == "application/oebps-package+xml")
                .unwrap_or(false)
        })
        .or_else(|| rootfiles.first())
        .ok_or_else(|| {
            ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("容器中没有 OPF 根文件")
        })?;
    let raw_opf = chosen_rootfile.attr("full-path").unwrap_or("").trim();
    let opf_path = validate_zip_path(raw_opf).ok_or_else(|| {
        ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("OPF 根文件路径无效")
    })?;
    if !archive.contains(&opf_path) {
        return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
            .with_detail("容器声明的 OPF 文件不存在"));
    }
    let opf = archive.read_xml(&opf_path)?;
    let package = if opf.name == "package" {
        opf.clone()
    } else {
        opf.find_first("package").cloned().ok_or_else(|| {
            ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("OPF 缺少 package")
        })?
    };
    check_cancel(cancel)?;

    // 2. Metadata, manifest and spine.
    let metadata = package.find_first("metadata");
    let title = metadata
        .and_then(|meta| meta.find_first("title"))
        .map(|node| collapse_ws(&node.text()))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| title_from_file_name(display_name));
    let author = metadata.and_then(|meta| {
        let mut creators = Vec::new();
        let mut nodes = Vec::new();
        meta.collect_local("creator", &mut nodes);
        for node in nodes {
            let name = collapse_ws(&node.text());
            if !name.is_empty() && !creators.iter().any(|item| item == &name) {
                creators.push(name);
            }
            if creators.len() >= 3 {
                break;
            }
        }
        if creators.is_empty() {
            None
        } else {
            Some(creators.join(" · "))
        }
    });
    let language = metadata
        .and_then(|meta| meta.find_first("language"))
        .map(|node| collapse_ws(&node.text()))
        .filter(|value| !value.is_empty());
    let mut cover_meta_id: Option<String> = None;
    if let Some(meta) = metadata {
        let mut metas = Vec::new();
        meta.collect_local("meta", &mut metas);
        for node in metas {
            let property = node.attr("property").unwrap_or("").trim();
            let name_attr = node.attr("name").unwrap_or("").trim();
            let content = node.attr("content").unwrap_or("").trim();
            let text_value = collapse_ws(&node.text());
            if property == "rendition:layout"
                && (text_value == "pre-paginated" || content == "pre-paginated")
            {
                return Err(ReaderError::new(ErrorCode::UnsupportedLayout, "epub")
                    .with_detail("此 EPUB 使用固定版式，暂不支持"));
            }
            if name_attr.eq_ignore_ascii_case("fixed-layout")
                && content.eq_ignore_ascii_case("true")
            {
                return Err(ReaderError::new(ErrorCode::UnsupportedLayout, "epub")
                    .with_detail("此 EPUB 使用固定版式，暂不支持"));
            }
            if name_attr.eq_ignore_ascii_case("cover") && !content.is_empty() {
                cover_meta_id = Some(content.to_string());
            }
            let _ = property;
        }
    }
    let mut manifest: HashMap<String, ManifestItem> = HashMap::new();
    let manifest_node = package.find_first("manifest").ok_or_else(|| {
        ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("OPF 缺少 manifest")
    })?;
    for node in manifest_node.elements().filter(|node| node.name == "item") {
        let Some(id) = node.attr("id").map(str::trim).filter(|id| !id.is_empty()) else {
            continue;
        };
        if manifest.contains_key(id) {
            push_warning(&mut warnings, "EPUB 清单包含重复条目 ID，已忽略后者");
            continue;
        }
        let href = node.attr("href").unwrap_or("");
        let path = resolve_href(&opf_path, href).and_then(|(path, _)| {
            if archive.contains(&path) {
                Some(path)
            } else {
                None
            }
        });
        let media_type = node.attr("media-type").unwrap_or("").trim().to_string();
        let properties: Vec<String> = node
            .attr("properties")
            .map(|value| value.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        manifest.insert(
            id.to_string(),
            ManifestItem {
                id: id.to_string(),
                path,
                media_type,
                properties,
                fallback: node.attr("fallback").map(str::to_string),
            },
        );
    }
    let spine_node = package.find_first("spine").ok_or_else(|| {
        ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("OPF 缺少 spine")
    })?;
    let ncx_id_attr = spine_node.attr("toc").map(str::to_string);
    let mut spine_refs = Vec::new();
    for node in spine_node.elements().filter(|node| node.name == "itemref") {
        let Some(idref) = node.attr("idref") else {
            continue;
        };
        spine_refs.push(SpineRef {
            idref: idref.to_string(),
            linear: !node
                .attr("linear")
                .map(|value| value.trim().eq_ignore_ascii_case("no"))
                .unwrap_or(false),
            properties: node
                .attr("properties")
                .map(|value| value.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default(),
        });
    }
    if spine_refs.is_empty() {
        return Err(
            ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB spine 没有任何章节")
        );
    }
    check_cancel(cancel)?;

    // 3. Encryption manifest: only unused/obfuscated fonts are tolerated.
    if archive.contains("META-INF/encryption.xml") {
        let encryption = archive.read_xml("META-INF/encryption.xml").map_err(|_| {
            ReaderError::new(ErrorCode::ProtectedContent, "epub")
                .with_detail("EPUB 加密清单无法解析，已按受保护内容处理")
        })?;
        let mut encrypted_data = Vec::new();
        encryption.collect_local("encrypteddata", &mut encrypted_data);
        for data in encrypted_data {
            let mut methods = Vec::new();
            data.collect_local("encryptionmethod", &mut methods);
            let algorithm = methods
                .first()
                .and_then(|node| node.attr("algorithm"))
                .unwrap_or("");
            let is_font_obfuscation = algorithm == "http://www.idpf.org/2008/embedding"
                || algorithm == "http://ns.adobe.com/pdf/enc#RC";
            let mut refs = Vec::new();
            data.collect_local("cipherreference", &mut refs);
            let uri = refs.first().and_then(|node| node.attr("uri")).unwrap_or("");
            let target_path = resolve_href("", uri).map(|(path, _)| path).or_else(|| {
                let trimmed = uri.trim_start_matches('/');
                validate_zip_path(trimmed)
            });
            let font_only = target_path
                .as_ref()
                .and_then(|path| {
                    manifest
                        .values()
                        .find(|item| item.path.as_deref() == Some(path.as_str()))
                })
                .map(|item| {
                    item.media_type.starts_with("font/")
                        || item.media_type.contains("font")
                        || item
                            .path
                            .as_deref()
                            .map(|path| {
                                let lower = path.to_ascii_lowercase();
                                lower.ends_with(".ttf")
                                    || lower.ends_with(".otf")
                                    || lower.ends_with(".woff")
                                    || lower.ends_with(".woff2")
                            })
                            .unwrap_or(false)
                })
                .unwrap_or(false);
            if !(is_font_obfuscation && font_only) {
                return Err(ReaderError::new(ErrorCode::ProtectedContent, "epub")
                    .with_detail("此书受 DRM 或内容加密保护，暂不支持"));
            }
        }
    }

    // 4. Determine navigation documents before reading the spine.
    let mut nav_candidates: Vec<&ManifestItem> = manifest
        .values()
        .filter(|item| item.properties.iter().any(|token| token == "nav"))
        .collect();
    nav_candidates.sort_by(|a, b| a.id.cmp(&b.id));
    let nav_item = nav_candidates.first().copied();
    let nav_path = nav_item.and_then(|item| item.path.clone());
    let mut nav_drafts: Vec<NavDraft> = Vec::new();
    if let Some(nav_path) = &nav_path {
        match archive
            .read(nav_path, MAX_XML_BYTES)
            .and_then(|bytes| parse_xml(&bytes, MAX_XML_DEPTH))
        {
            Ok(nav_root) => {
                nav_drafts = parse_nav_toc(&nav_root);
                for draft in &mut nav_drafts {
                    draft.base_path = nav_path.clone();
                }
            }
            Err(_) => push_warning(&mut warnings, "EPUB 导航文件无法解析，将尝试重建目录"),
        }
    }
    if nav_drafts.is_empty() {
        let ncx_path = ncx_id_attr
            .as_ref()
            .and_then(|id| manifest.get(id))
            .and_then(|item| item.path.clone())
            .or_else(|| {
                let mut items: Vec<&ManifestItem> = manifest
                    .values()
                    .filter(|item| item.media_type == "application/x-dtbncx+xml")
                    .collect();
                items.sort_by(|a, b| a.id.cmp(&b.id));
                items.first().and_then(|item| item.path.clone())
            });
        if let Some(ncx_path) = ncx_path {
            if let Ok(ncx_root) = archive.read_xml(&ncx_path) {
                nav_drafts = parse_ncx_toc(&ncx_root);
                for draft in &mut nav_drafts {
                    draft.base_path = ncx_path.clone();
                }
            } else {
                push_warning(&mut warnings, "EPUB NCX 目录无法解析，将尝试重建目录");
            }
        }
    }
    check_cancel(cancel)?;

    // 5. Build the spine reading order: linear main documents first, then
    //    auxiliary (linear="no") documents for on-demand link targets.
    let mut docs: Vec<SpineDoc> = Vec::new();
    let mut occurrence_counter: HashMap<String, u32> = HashMap::new();
    let mut main_count = 0usize;
    let mut auxiliary_count = 0usize;
    for pass_main in [true, false] {
        for (spine_idx, spine_ref) in spine_refs.iter().enumerate() {
            if spine_ref.linear != pass_main {
                continue;
            }
            let pre_paginated = spine_ref
                .properties
                .iter()
                .any(|token| token == "rendition:layout-pre-paginated");
            if pre_paginated && pass_main {
                return Err(ReaderError::new(ErrorCode::UnsupportedLayout, "epub")
                    .with_detail("章节使用固定版式，暂不支持"));
            }
            let readable = match resolve_readable_item(&spine_ref.idref, &manifest, &archive) {
                Ok(value) => value,
                Err(error) if pass_main => return Err(error),
                Err(_) => {
                    push_warning(&mut warnings, "已跳过一个不受支持的辅助文档");
                    None
                }
            };
            let Some(path) = readable else {
                if pass_main {
                    return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                        .with_detail(format!("第 {} 节内容缺失或格式不受支持", spine_idx + 1)));
                }
                push_warning(&mut warnings, "已跳过一个无法读取的辅助文档");
                continue;
            };
            if !pass_main && nav_path.as_deref() == Some(path.as_str()) {
                continue;
            }
            let occurrence = occurrence_counter.entry(path.clone()).or_insert(0);
            docs.push(SpineDoc {
                path,
                occurrence: *occurrence,
                is_main: pass_main,
                spine_position: spine_idx,
            });
            *occurrence += 1;
            if pass_main {
                main_count += 1;
            } else {
                auxiliary_count += 1;
            }
        }
    }
    if main_count == 0 {
        return Err(
            ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB 没有可读的主文章节")
        );
    }
    let doc_occurrence: HashMap<String, u32> = {
        let mut map = HashMap::new();
        for doc in &docs {
            map.entry(doc.path.clone()).or_insert(doc.occurrence);
        }
        map
    };
    let _ = auxiliary_count;

    // 6. Cover: EPUB3 cover-image, EPUB2 meta cover, then first in-book image.
    let cover_item = manifest
        .values()
        .find(|item| item.properties.iter().any(|token| token == "cover-image"))
        .or_else(|| cover_meta_id.as_ref().and_then(|id| manifest.get(id)));
    let mut cover: Option<CoverImage> = None;
    if let Some(item) = cover_item {
        if let Some(item_path) = &item.path {
            match archive
                .read(item_path, IMAGE_MAX_COMPRESSED_BYTES)
                .and_then(|bytes| {
                    validate_image_bytes(&bytes, IMAGE_MAX_COMPRESSED_BYTES)
                        .map(|meta| (bytes, meta))
                }) {
                Ok((bytes, meta)) => {
                    cover = Some(CoverImage {
                        data: bytes,
                        mime: meta.mime,
                        width: meta.width,
                        height: meta.height,
                    });
                }
                Err(_) => push_warning(&mut warnings, "封面图片无法读取，已生成文字书封"),
            }
        }
    }
    check_cancel(cancel)?;

    // 7. Parse every spine document into structured blocks.
    let mut images = ImageRegistry::new();
    let mut sources: Vec<ParsedSource> = Vec::new();
    let mut targets: Vec<TargetDraft> = Vec::new();
    let mut all_headings: Vec<HeadingLink> = Vec::new();
    let mut fallback_cover_path: Option<String> = None;
    let mut block_count: u32 = 0;
    let mut main_seen = 0usize;
    for doc in &docs {
        check_cancel(cancel)?;
        let bytes = archive.read(&doc.path, MAX_XML_BYTES).map_err(|error| {
            if doc.is_main {
                ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail(format!("无法读取第 {} 节正文", doc.spine_position + 1))
            } else {
                error
            }
        })?;
        let xml = parse_xml(&bytes, MAX_XML_DEPTH).map_err(|error| {
            if doc.is_main {
                ReaderError::new(ErrorCode::BrokenEpub, "epub")
                    .with_detail(format!("第 {} 节 XHTML 无法解析", doc.spine_position + 1))
            } else {
                error
            }
        })?;
        let body = xml.find_first("body").unwrap_or(&xml);
        let mut parser = DocParser::new(
            &mut archive,
            &mut images,
            &mut warnings,
            &doc.path,
            doc.occurrence,
            block_count,
            &doc_occurrence,
        );
        let mut env = Env::default();
        parser.walk_mixed(&body.children, &mut env);
        if parser.blocks.is_empty() {
            // Many EPUB2 books put an image-only cover/title page first in the
            // spine, using SVG wrappers that are intentionally skipped above.
            // Such pages have no readable blocks; they must not abort the whole
            // book. Keep the remaining non-empty sections and let the TOC
            // resolver drop entries that point only at skipped pages.
            push_warning(&mut warnings, "已跳过没有可显示正文的章节");
            continue;
        }
        let block_count_now = parser.blocks.len() as u32;
        // Source start target (empty fragment).
        let first_block_no = parser.blocks[0].no;
        parser.register_anchor("", first_block_no);
        let parser_path = parser.doc_path.to_string();
        let parser_occurrence = parser.occurrence;
        let is_main = doc.is_main;
        let parsed_blocks = std::mem::take(&mut parser.blocks);
        let parsed_targets = std::mem::take(&mut parser.targets);
        let parsed_headings = std::mem::take(&mut parser.headings);
        let first_image = parser.first_image_path.take();
        if doc.is_main {
            main_seen += 1;
            if fallback_cover_path.is_none() {
                fallback_cover_path = first_image;
            }
        }
        sources.push(ParsedSource {
            source_key: parser_path,
            occurrence: parser_occurrence,
            is_main,
            blocks: parsed_blocks,
        });
        targets.extend(parsed_targets);
        all_headings.extend(parsed_headings);
        block_count += block_count_now;
        let _ = main_seen;
    }
    if sources.is_empty() {
        return Err(
            ReaderError::new(ErrorCode::EmptyContent, "epub").with_detail("EPUB 没有可显示的正文")
        );
    }
    if !sources.iter().any(|source| source.is_main) {
        return Err(
            ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail("EPUB 没有可读的主文章节")
        );
    }
    let resources = std::mem::take(&mut images.resources);

    // 8. Resolve internal links now that every source and target exists.
    let source_ordinal: HashMap<(String, u32), usize> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| ((source.source_key.clone(), source.occurrence), index))
        .collect();
    let target_set: HashSet<(String, u32, String)> = targets
        .iter()
        .map(|target| {
            (
                target.source_key.clone(),
                target.occurrence,
                target.fragment.clone(),
            )
        })
        .collect();
    for source in &mut sources {
        resolve_links_in_source(&mut source.blocks, &source_ordinal, &target_set);
    }

    // 9. Navigation: use nav/NCX when valid; fall back to headings, then to
    //    spine-ordered chapter names.
    let mut toc: Vec<TocDraft> = Vec::new();
    let mut invalid_nav = 0usize;
    for draft in &nav_drafts {
        let Some((path, raw_fragment)) = resolve_href(&draft.base_path, &draft.href) else {
            invalid_nav += 1;
            continue;
        };
        let Some((occurrence, _)) = source_ordinal
            .get(&(
                path.clone(),
                doc_occurrence.get(&path).copied().unwrap_or(0),
            ))
            .map(|index| (sources[*index].occurrence, index))
        else {
            invalid_nav += 1;
            continue;
        };
        let wanted = raw_fragment.unwrap_or_default();
        let actual = if target_set.contains(&(path.clone(), occurrence, wanted.clone())) {
            wanted
        } else if target_set.contains(&(path.clone(), occurrence, String::new())) {
            String::new()
        } else {
            invalid_nav += 1;
            continue;
        };
        toc.push(TocDraft {
            depth: draft.depth.min(16),
            title: draft.title.clone(),
            source_key: path,
            occurrence,
            fragment: actual,
        });
    }
    if invalid_nav > 0 {
        push_warning(
            &mut warnings,
            &format!("已忽略 {invalid_nav} 个无法解析的目录项"),
        );
    }
    if toc.is_empty() {
        for heading in &all_headings {
            let is_main_heading = source_ordinal
                .get(&(heading.source_key.clone(), heading.occurrence))
                .map(|index| sources[*index].is_main)
                .unwrap_or(false);
            if !is_main_heading {
                continue;
            }
            if target_set.contains(&(
                heading.source_key.clone(),
                heading.occurrence,
                heading.fragment.clone(),
            )) {
                toc.push(TocDraft {
                    depth: heading.depth.min(16),
                    title: heading.title.clone(),
                    source_key: heading.source_key.clone(),
                    occurrence: heading.occurrence,
                    fragment: heading.fragment.clone(),
                });
            }
        }
    }
    if toc.is_empty() {
        let mut chapter_no = 0usize;
        for source in sources.iter().filter(|source| source.is_main) {
            chapter_no += 1;
            toc.push(TocDraft {
                depth: 0,
                title: format!("第 {chapter_no} 章"),
                source_key: source.source_key.clone(),
                occurrence: source.occurrence,
                fragment: String::new(),
            });
        }
    }

    // 10. A missing cover legitimately degrades to the UI's generated text
    // cover. Only an explicitly declared cover image is used; an arbitrary
    // body image is not silently promoted.
    let _ = fallback_cover_path;

    let book = ParsedBook {
        title: title.chars().take(160).collect(),
        author,
        language,
        encoding: None,
        sources,
        toc,
        targets,
        resources,
        cover,
        warnings,
    };
    book.validate()?;
    Ok(book)
}

fn check_cancel(cancel: &AtomicBool) -> ReaderResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(ReaderError::new(ErrorCode::Cancelled, "epub"))
    } else {
        Ok(())
    }
}

/// Cheap container sniffing for files without an extension. A plain ZIP is
/// not accepted: the root `mimetype` entry must carry the EPUB media type.
pub fn has_epub_mimetype(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(mut archive) = ZipArchive::new(file) else {
        return false;
    };
    let Ok(entry) = archive.by_name("mimetype") else {
        return false;
    };
    let mut data = Vec::new();
    entry.take(128).read_to_end(&mut data).is_ok()
        && String::from_utf8_lossy(&data).trim() == "application/epub+zip"
}
