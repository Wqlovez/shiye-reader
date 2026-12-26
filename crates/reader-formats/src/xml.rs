//! Small, bounded XML DOM used by the EPUB adapter.
//!
//! The parser never loads external DTDs or resolves custom entities. Common
//! XHTML named entities that rely on the HTML DTD are mapped explicitly.

use quick_xml::events::Event;
use quick_xml::Reader;
use reader_model::{ErrorCode, ReaderError, ReaderResult};

const MAX_NODES: usize = 250_000;
const MAX_ATTR_LEN: usize = 128 * 1024;

#[derive(Debug, Clone)]
pub enum XChild {
    Element(XNode),
    Text(String),
}

#[derive(Debug, Clone)]
pub struct XNode {
    /// Local tag name, ASCII lowercased.
    pub name: String,
    /// Raw attribute names and decoded values.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XChild>,
}

impl XNode {
    pub fn elements(&self) -> impl Iterator<Item = &XNode> {
        self.children.iter().filter_map(|child| match child {
            XChild::Element(node) => Some(node),
            XChild::Text(_) => None,
        })
    }

    pub fn attr_exact(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn attr(&self, local_name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| attr_local(key) == local_name.to_ascii_lowercase())
            .map(|(_, value)| value.as_str())
    }

    pub fn attr_tokens(&self, local_name: &str) -> Vec<&str> {
        self.attr(local_name)
            .map(|value| value.split_whitespace().collect())
            .unwrap_or_default()
    }

    pub fn has_attr_token(&self, local_name: &str, token: &str) -> bool {
        self.attr_tokens(local_name)
            .iter()
            .any(|item| *item == token)
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        collect_text(self, &mut out);
        out
    }

    pub fn find_first(&self, local: &str) -> Option<&XNode> {
        if self.name == local {
            return Some(self);
        }
        for child in self.elements() {
            if let Some(found) = child.find_first(local) {
                return Some(found);
            }
        }
        None
    }

    pub fn collect_local<'a>(&'a self, local: &str, out: &mut Vec<&'a XNode>) {
        if self.name == local {
            out.push(self);
        }
        for child in self.elements() {
            child.collect_local(local, out);
        }
    }
}

fn collect_text(node: &XNode, out: &mut String) {
    for child in &node.children {
        match child {
            XChild::Text(text) => out.push_str(text),
            XChild::Element(element) => collect_text(element, out),
        }
    }
}

pub fn attr_local(key: &str) -> String {
    key.rsplit(':').next().unwrap_or(key).to_ascii_lowercase()
}

pub fn tag_local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase()
}

pub fn collapse_ws(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_space = false;
    for ch in value.chars() {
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
    out.trim().to_string()
}

fn xml_error(message: impl Into<String>) -> ReaderError {
    ReaderError::new(ErrorCode::BrokenEpub, "epub").with_detail(message)
}

/// Decodes XML bytes to UTF-8. EPUB XML documents are UTF-8/UTF-16 by spec;
/// for older HTML-ish XHTML we also accept windows-1252 as a graceful fallback.
pub fn decode_xml_bytes(bytes: &[u8]) -> ReaderResult<String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(bytes[3..].to_vec()).map_err(|_| xml_error("XML 文本编码无效"));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, errors) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        if errors {
            return Err(xml_error("XML UTF-16 文本损坏"));
        }
        return Ok(text.into_owned());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, errors) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        if errors {
            return Err(xml_error("XML UTF-16 文本损坏"));
        }
        return Ok(text.into_owned());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_string()),
        Err(_) => {
            let (text, _, errors) = encoding_rs::WINDOWS_1252.decode(bytes);
            if errors {
                return Err(xml_error("XML 文本编码无效"));
            }
            Ok(text.into_owned())
        }
    }
}

/// Parses a single XML document under a node and nesting limit. Text nodes
/// and attributes are unescaped once, including HTML5 named entities used by
/// some XHTML-based EPUBs.
pub fn parse_xml(bytes: &[u8], max_depth: usize) -> ReaderResult<XNode> {
    let text = decode_xml_bytes(bytes)?;
    if text.contains('\0') {
        return Err(xml_error("XML 包含空字节"));
    }
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!ENTITY") {
        return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
            .with_detail("不允许 XML 自定义实体声明"));
    }
    let mut reader = Reader::from_str(&text);
    let mut stack: Vec<XNode> = Vec::new();
    let mut root: Option<XNode> = None;
    let mut node_count = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                node_count += 1;
                if node_count > MAX_NODES {
                    return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                        .with_detail("XML 节点数超出限制"));
                }
                if stack.len() + 1 > max_depth {
                    return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                        .with_detail("XML 嵌套层级超出限制"));
                }
                let node = node_from_start(&element, reader.decoder())?;
                stack.push(node);
            }
            Ok(Event::Empty(element)) => {
                node_count += 1;
                if node_count > MAX_NODES {
                    return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                        .with_detail("XML 节点数超出限制"));
                }
                if stack.len() + 1 > max_depth {
                    return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                        .with_detail("XML 嵌套层级超出限制"));
                }
                let node = node_from_start(&element, reader.decoder())?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XChild::Element(node));
                } else if root.is_none() {
                    root = Some(node);
                } else {
                    return Err(xml_error("XML 存在多个根节点"));
                }
            }
            Ok(Event::End(_)) => {
                let Some(node) = stack.pop() else {
                    return Err(xml_error("XML 结束标签不匹配"));
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XChild::Element(node));
                } else if root.is_none() {
                    root = Some(node);
                } else {
                    return Err(xml_error("XML 存在多个根节点"));
                }
            }
            Ok(Event::Text(data)) => {
                let decoded = data.unescape().map_err(|_| xml_error("XML 实体无法解析"))?;
                if !decoded.is_empty() {
                    let Some(parent) = stack.last_mut() else {
                        if decoded.trim().is_empty() {
                            continue;
                        }
                        return Err(xml_error("XML 根节点外存在文本"));
                    };
                    push_text_child(parent, decoded.into_owned());
                }
            }
            Ok(Event::CData(data)) => {
                let decoded = String::from_utf8(data.into_inner().into_owned())
                    .map_err(|_| xml_error("XML CDATA 编码无效"))?;
                if let Some(parent) = stack.last_mut() {
                    push_text_child(parent, decoded);
                }
            }
            Ok(Event::DocType(data)) => {
                let raw = String::from_utf8_lossy(data.as_ref());
                if raw.contains('[') || raw.to_ascii_uppercase().contains("ENTITY") {
                    return Err(ReaderError::new(ErrorCode::BrokenEpub, "epub")
                        .with_detail("不允许内部 DTD 子集或实体声明"));
                }
            }
            Ok(Event::Comment(_)) | Ok(Event::Decl(_)) | Ok(Event::PI(_)) => {}
            Ok(Event::Eof) => break,
            Err(error) => return Err(xml_error(format!("XML 无法解析：{error}"))),
        }
    }
    if !stack.is_empty() {
        return Err(xml_error("XML 标签未闭合"));
    }
    root.ok_or_else(|| xml_error("XML 缺少根节点"))
}

fn node_from_start(
    element: &quick_xml::events::BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
) -> ReaderResult<XNode> {
    let name = std::str::from_utf8(element.name().as_ref())
        .map_err(|_| xml_error("XML 标签名编码无效"))?
        .to_string();
    let name = tag_local(&name);
    let mut attrs = Vec::new();
    for attr in element.attributes().with_checks(false) {
        let attr = attr.map_err(|_| xml_error("XML 属性无法解析"))?;
        let key = std::str::from_utf8(attr.key.as_ref())
            .map_err(|_| xml_error("XML 属性名编码无效"))?
            .to_string();
        let value = attr
            .decode_and_unescape_value(decoder)
            .map_err(|_| xml_error("XML 属性值无法解析"))?
            .into_owned();
        if key.len() > MAX_ATTR_LEN || value.len() > MAX_ATTR_LEN * 4 {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "epub")
                .with_detail("XML 属性长度超出限制"));
        }
        attrs.push((key, value));
    }
    Ok(XNode {
        name,
        attrs,
        children: Vec::new(),
    })
}

fn push_text_child(parent: &mut XNode, text: String) {
    if let Some(XChild::Text(previous)) = parent.children.last_mut() {
        previous.push_str(&text);
    } else {
        parent.children.push(XChild::Text(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_are_decoded_once_in_text_and_attributes() {
        let doc = parse_xml(
            b"<doc title=\"A &amp; B &nbsp; C\"><p>M&amp;M &mdash; &#x4e2d;</p></doc>",
            8,
        )
        .unwrap();
        assert_eq!(doc.attr("title"), Some("A & B \u{00A0} C"));
        assert_eq!(doc.find_first("p").unwrap().text(), "M&M — 中");
    }
}
