use reader_formats::*;
use reader_model::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(path)
}

fn parse(format: BookFormat, path: &str, encoding: Option<&str>) -> ParsedBook {
    parse_book(
        format,
        &fixture(path),
        &ParseOptions {
            encoding: encoding.map(str::to_string),
        },
        &AtomicBool::new(false),
        path.rsplit('/').next().unwrap_or(path),
    )
    .unwrap_or_else(|error| panic!("parse {path}: {error:?}"))
}

fn all_inlines(book: &ParsedBook) -> Vec<Inline> {
    let mut out = Vec::new();
    for block in book.blocks() {
        match &block.kind {
            BlockKind::Heading { inlines, .. }
            | BlockKind::Paragraph { inlines }
            | BlockKind::Quote { inlines }
            | BlockKind::ListItem { inlines, .. } => out.extend(inlines.iter().cloned()),
            BlockKind::Table { header, rows, .. } => {
                for cell in header {
                    out.extend(cell.iter().cloned());
                }
                for row in rows {
                    for cell in row {
                        out.extend(cell.iter().cloned());
                    }
                }
            }
            BlockKind::Image {
                resource_id,
                alt,
                width,
                height,
                ref_key,
                remote,
                bindable,
            } => out.push(Inline::Image {
                resource_id: resource_id.clone(),
                alt: alt.clone(),
                width: *width,
                height: *height,
                ref_key: ref_key.clone(),
                remote: *remote,
                bindable: *bindable,
            }),
            _ => {}
        }
    }
    out
}

#[test]
fn txt_utf8_preserves_lines_and_chapters() {
    let path = fixture("txt/utf8_chapters.txt");
    let detection = detect_text(&path).unwrap();
    assert!(detection.confident);
    assert_eq!(detection.encoding.as_deref(), Some("utf-8"));
    let book = parse(BookFormat::Txt, "txt/utf8_chapters.txt", None);
    assert_eq!(book.encoding.as_deref(), Some("utf-8"));
    let titles: Vec<_> = book.toc.iter().map(|entry| entry.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["第一章 清晨", "第二章 雨后的石桥", "第三章 归途"]
    );
    assert_eq!(
        book.blocks().last().unwrap().canonical_text(),
        "最后一行没有换行符"
    );
    // "我读到第三章的时候" is body text, not a chapter heading.
    assert!(book
        .blocks()
        .any(|block| matches!(block.kind, BlockKind::Paragraph { .. })
            && block.canonical_text() == "我读到第三章的时候，仍然记得那阵雨声。"));
    assert!(book
        .blocks()
        .any(|block| block.canonical_text() == "　　桥下停着一条小船，船篷上落满了细碎的白花。"));
    assert!(book.blocks().any(|block| block.canonical_text().is_empty()));
    // Three headings, three start targets (empty + h0 + h1 + h2).
    assert_eq!(book.targets.len(), 4);
    for entry in &book.toc {
        assert!(book
            .targets
            .iter()
            .any(|target| target.fragment == entry.fragment));
    }
}

#[test]
fn gb18030_requires_confirmation_and_decodes_exactly() {
    let path = fixture("txt/gb18030_chapters.txt");
    let detection = detect_text(&path).unwrap();
    assert!(!detection.confident);
    assert!(!detection.looks_binary);
    let err = parse_book(
        BookFormat::Txt,
        &path,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "gb18030_chapters.txt",
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::EncodingRequired);
    let book = parse(BookFormat::Txt, "txt/gb18030_chapters.txt", Some("gb18030"));
    let utf8 = parse(BookFormat::Txt, "txt/utf8_chapters.txt", None);
    assert_eq!(
        book.blocks().map(Block::canonical_text).collect::<Vec<_>>(),
        utf8.blocks().map(Block::canonical_text).collect::<Vec<_>>()
    );
    let preview = preview_text_samples(&path, "gb18030").unwrap();
    assert!(preview[0].text.contains("第一章 清晨"));
    assert!(!preview[1].text.is_empty());
}

#[test]
fn utf16_boms_are_confident_and_match_utf8() {
    let utf8 = parse(BookFormat::Txt, "txt/utf8_chapters.txt", None);
    for file in ["txt/utf16le_chapters.txt", "txt/utf16be_chapters.txt"] {
        let detection = detect_text(&fixture(file)).unwrap();
        assert!(detection.confident, "{file}");
        let book = parse(BookFormat::Txt, file, None);
        assert_eq!(
            book.blocks().map(Block::canonical_text).collect::<Vec<_>>(),
            utf8.blocks().map(Block::canonical_text).collect::<Vec<_>>()
        );
    }
    let bom = parse(BookFormat::Txt, "txt/utf8_bom.txt", None);
    assert!(!bom
        .blocks()
        .next()
        .unwrap()
        .canonical_text()
        .starts_with('\u{feff}'));
}

#[test]
fn txt_newlines_empty_blocks_and_blank_files() {
    let book = parse(BookFormat::Txt, "txt/mixed_newlines.txt", None);
    let texts: Vec<_> = book.blocks().map(Block::canonical_text).collect();
    assert_eq!(texts, vec!["第一行", "第二行", "第三行", "", "末行"]);
    let blank = fixture("txt/whitespace_only.txt");
    let err = parse_book(
        BookFormat::Txt,
        &blank,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "blank.txt",
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::EmptyContent);
}

#[test]
fn txt_long_line_splits_without_loss_and_unicode_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.txt");
    let long: String = "字".repeat(5_000);
    let content = format!("{long}\n\n甲😀乙");
    std::fs::write(&path, content.as_bytes()).unwrap();
    let book = parse_book(
        BookFormat::Txt,
        &path,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "long.txt",
    )
    .unwrap();
    let first_two: String = book.blocks().take(2).map(Block::canonical_text).collect();
    assert_eq!(first_two, long);
    assert!(book.blocks().nth(0).unwrap().no == 0);
    assert!(!book.blocks().nth(0).unwrap().continuation);
    assert!(book.blocks().nth(1).unwrap().continuation);
    let emoji = book.blocks().last().unwrap().canonical_text();
    assert_eq!(emoji, "甲😀乙");
    assert_eq!(emoji.encode_utf16().count(), 4);
    assert!(!is_utf16_boundary(&emoji, 2));
    assert!(is_utf16_boundary(&emoji, 3));
    assert_eq!(snap_utf16_to_grapheme(&emoji, 2), 1);
    assert_eq!(&grapheme_quote_at(&emoji, 3, 32), "乙");
}

#[test]
fn txt_short_and_long_fallback_toc() {
    let dir = tempfile::tempdir().unwrap();
    let short = dir.path().join("short.txt");
    std::fs::write(&short, "普通文章。\n\n没有章节标题。").unwrap();
    let book = parse_book(
        BookFormat::Txt,
        &short,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "无题.txt",
    )
    .unwrap();
    assert_eq!(book.toc.len(), 1);
    assert_eq!(book.toc[0].title, "全文");
    assert_eq!(book.title, "无题");

    let long = dir.path().join("long_novel.txt");
    let mut content = String::new();
    for index in 0..30 {
        content.push_str(&format!("第{index}段 {}\n\n", "字".repeat(1100)));
    }
    std::fs::write(&long, content).unwrap();
    let book = parse_book(
        BookFormat::Txt,
        &long,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "long_novel.txt",
    )
    .unwrap();
    assert!(book.toc.len() >= 2);
    assert_eq!(book.toc[0].title, "位置 1");
    assert!(book.toc[1].title.starts_with("位置 "));
    let target = book
        .targets
        .iter()
        .find(|target| target.fragment == book.toc[1].fragment)
        .unwrap();
    assert!(target.block_no > 0);
}

#[test]
fn markdown_core_features_are_structured_not_html() {
    let book = parse(BookFormat::Md, "md/walking_notes.md", None);
    assert_eq!(book.title, "行走笔记");
    let heading_titles: Vec<_> = book
        .toc
        .iter()
        .map(|entry| (entry.depth, entry.title.as_str()))
        .collect();
    assert_eq!(
        heading_titles,
        vec![(0, "行走笔记"), (1, "清单"), (1, "清单"), (2, "附录"),]
    );
    // Duplicate heading slugs are unique and both targets resolve.
    assert!(book.targets.iter().any(|target| target.fragment == "清单"));
    assert!(book
        .targets
        .iter()
        .any(|target| target.fragment == "清单-1"));

    let tasks: Vec<_> = book
        .blocks()
        .filter_map(|block| match &block.kind {
            BlockKind::ListItem {
                checked,
                marker,
                depth,
                ..
            } => Some((*checked, marker.clone(), *depth)),
            _ => None,
        })
        .collect();
    assert!(tasks.contains(&(Some(true), "•".into(), 0)));
    assert!(tasks.contains(&(Some(false), "•".into(), 0)));
    assert!(tasks
        .iter()
        .any(|(checked, _, depth)| *checked == None && *depth == 1));

    let code = book
        .blocks()
        .find_map(|block| match &block.kind {
            BlockKind::Code { language, text } => Some((language.clone(), text.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(code.0.as_deref(), Some("rust"));
    assert!(code.1.contains("    println!(\"出发\");"));

    let table = book
        .blocks()
        .find_map(|block| match &block.kind {
            BlockKind::Table {
                align,
                header,
                rows,
            } => Some((align.clone(), header.clone(), rows.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(table.0.len(), 3);
    assert_eq!(table.0[1], ColumnAlign::Right);
    assert_eq!(table.1.len(), 3);
    assert_eq!(table.2.len(), 2);

    let inlines = all_inlines(&book);
    let internal_links: Vec<_> = inlines
        .iter()
        .filter_map(|inline| match inline {
            Inline::Link {
                text,
                target_id,
                href,
                ..
            } => Some((text.clone(), target_id.clone(), href.clone())),
            _ => None,
        })
        .collect();
    let back = internal_links
        .iter()
        .find(|(text, _, _)| text == "回到开头")
        .unwrap();
    assert!(back.1.as_deref().unwrap().ends_with(":行走笔记"));
    assert!(back.2.is_none());
    let footnote = inlines
        .iter()
        .find_map(|inline| match inline {
            Inline::FootnoteRef { label, target_id } => Some((label.clone(), target_id.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(footnote.0, "1");
    assert!(footnote.1.is_some());
    assert!(book
        .blocks()
        .any(|block| block.canonical_text().contains("这是脚注正文")));

    let images: Vec<_> = inlines
        .iter()
        .filter_map(|inline| match inline {
            Inline::Image {
                resource_id,
                alt,
                remote,
                bindable,
                ..
            } => Some((resource_id.clone(), alt.clone(), *remote, *bindable)),
            _ => None,
        })
        .collect();
    assert!(images.iter().any(|(id, alt, remote, bindable)| id.is_some()
        && alt == "路线图"
        && !*remote
        && *bindable));
    assert!(images
        .iter()
        .any(|(_, alt, remote, _)| alt == "远程图" && *remote));
    assert!(images
        .iter()
        .any(|(id, alt, remote, _)| id.is_some() && alt == "内嵌图" && !*remote));
    assert!(book
        .resources
        .iter()
        .any(|resource| resource.kind == ResourceKind::Attachment && resource.data.is_none()));
    assert!(book
        .resources
        .iter()
        .any(|resource| resource.kind == ResourceKind::Inline && resource.data.is_some()));

    // Raw HTML is literal text, never executed or interpreted as markup.
    let raw_html = book
        .blocks()
        .find(|block| block.canonical_text().contains("onerror"))
        .unwrap()
        .canonical_text();
    assert!(raw_html.contains("<img src=\"x\" onerror="));
    assert!(!book
        .blocks()
        .any(|block| block.canonical_text().contains("window.__evil")));
}

#[test]
fn epub3_spine_nav_images_and_auxiliary_notes() {
    let book = parse(BookFormat::Epub, "epub/epub3.epub", None);
    assert_eq!(book.title, "江南日记");
    assert_eq!(book.author.as_deref(), Some("林溪"));
    assert_eq!(book.language.as_deref(), Some("zh-CN"));
    assert!(book.cover.is_some());
    let main_keys: Vec<_> = book
        .sources
        .iter()
        .filter(|source| source.is_main)
        .map(|source| source.source_key.as_str())
        .collect();
    assert_eq!(
        main_keys,
        vec!["OPS/Text/part10.xhtml", "OPS/Text/part2.xhtml"]
    );
    let aux = book.sources.iter().find(|source| !source.is_main).unwrap();
    assert_eq!(aux.source_key, "OPS/Notes/notes.xhtml");
    // Main documents are all indexed before the auxiliary document.
    let aux_first_block = aux.blocks.first().unwrap().no;
    assert!(book
        .sources
        .iter()
        .filter(|source| source.is_main)
        .flat_map(|source| source.blocks.iter())
        .all(|block| block.no < aux_first_block));

    let toc_titles: Vec<_> = book.toc.iter().map(|entry| entry.title.as_str()).collect();
    assert_eq!(
        toc_titles,
        vec!["第一章 清晨", "第二章 雨后的石桥", "桥下的小船"]
    );
    assert_eq!(book.toc[2].depth, 1);
    assert!(book
        .warnings
        .iter()
        .any(|warning| warning.contains("无法解析的目录项")));

    // Spine order, not lexical filename order, controls the reading stream.
    assert!(book
        .blocks()
        .next()
        .unwrap()
        .canonical_text()
        .contains("第一章 清晨"));
    // Scripts and hidden elements are not emitted.
    assert!(!book
        .blocks()
        .any(|block| block.canonical_text().contains("window.__evil")));
    assert!(!book
        .blocks()
        .any(|block| block.canonical_text().contains("隐藏文字")));
    assert!(book
        .blocks()
        .any(|block| matches!(block.kind, BlockKind::Quote { .. })));
    assert!(book
        .blocks()
        .any(|block| matches!(block.kind, BlockKind::Table { .. })));
    assert!(book
        .blocks()
        .any(|block| matches!(block.kind, BlockKind::Code { .. })));
    let list_items: Vec<_> = book
        .blocks()
        .filter_map(|block| match &block.kind {
            BlockKind::ListItem { depth, marker, .. } => Some((*depth, marker.clone())),
            _ => None,
        })
        .collect();
    assert!(list_items.iter().any(|(depth, _)| *depth == 0));
    assert!(list_items
        .iter()
        .any(|(depth, marker)| *depth == 1 && marker == "1."));

    let inlines = all_inlines(&book);
    // Valid body image has a resource and dimensions; remote/missing images
    // become placeholders rather than requests.
    let images: Vec<_> = inlines
        .iter()
        .filter_map(|inline| match inline {
            Inline::Image {
                resource_id,
                alt,
                remote,
                width,
                height,
                ..
            } => Some((resource_id.clone(), alt.clone(), *remote, *width, *height)),
            _ => None,
        })
        .collect();
    assert!(images.iter().any(|(id, alt, remote, w, h)| id.is_some()
        && alt == "雨后的石桥"
        && !*remote
        && w.is_some()
        && h.is_some()));
    assert!(images
        .iter()
        .any(|(_, alt, remote, ..)| alt == "远程图" && *remote));
    assert!(images
        .iter()
        .any(|(id, alt, remote, ..)| id.is_none() && alt == "缺失图片" && !*remote));
    assert_eq!(book.resources.len(), 1);
    assert_eq!(book.resources[0].ref_key, "OPS/Images/bridge.png");

    // Internal link to a cross-document fragment resolves to a target id.
    let jump = inlines
        .iter()
        .find_map(|inline| match inline {
            Inline::Link {
                text,
                target_id,
                href,
                ..
            } if text == "跳到石桥" => Some((target_id.clone(), href.clone())),
            _ => None,
        })
        .unwrap();
    assert!(jump.1.is_none());
    let target_id = jump.0.unwrap();
    assert!(target_id.ends_with(":bridge"));
    let target = book
        .targets
        .iter()
        .find(|target| target.source_key == "OPS/Text/part2.xhtml" && target.fragment == "bridge")
        .unwrap();
    assert_eq!(
        book.blocks()
            .find(|block| block.no == target.block_no)
            .unwrap()
            .canonical_text(),
        "第二章 雨后的石桥"
    );
    // Footnote link points at the auxiliary document; external links remain copyable hrefs.
    let footnote = inlines
        .iter()
        .find_map(|inline| match inline {
            Inline::Link {
                text, target_id, ..
            } if text == "脚注" => target_id.clone(),
            _ => None,
        })
        .unwrap();
    assert!(footnote.ends_with(":note1"));
    assert!(inlines.iter().any(|inline| matches!(inline, Inline::Link { text, href: Some(href), .. } if text == "外部链接" && href.starts_with("https://"))));
    // These tests intentionally include <script> in fixtures; ensure parser tolerates it safely.
}

#[test]
fn epub2_uses_ncx_cover_and_spine_order() {
    let book = parse(BookFormat::Epub, "epub/epub2.epub", None);
    assert_eq!(book.title, "旧时光");
    assert_eq!(book.author.as_deref(), Some("沈青"));
    assert!(book.cover.is_some());
    let main_keys: Vec<_> = book
        .sources
        .iter()
        .filter(|source| source.is_main)
        .map(|source| source.source_key.as_str())
        .collect();
    assert_eq!(main_keys, vec!["OPS/Text/b.xhtml", "OPS/Text/a.xhtml"]);
    let titles: Vec<_> = book.toc.iter().map(|entry| entry.title.as_str()).collect();
    assert_eq!(titles, vec!["第一章 旧站台", "第二章 新雪"]);
    let first_target = book
        .targets
        .iter()
        .find(|target| target.source_key == "OPS/Text/b.xhtml" && target.fragment == "old")
        .unwrap();
    assert_eq!(
        book.blocks()
            .find(|block| block.no == first_target.block_no)
            .unwrap()
            .canonical_text(),
        "第一章 旧站台"
    );
    assert_eq!(book.resources.len(), 1);
}

#[test]
fn epub_degrades_or_rejects_as_specified() {
    let base = fixture("epub");
    let run = |name: &str| {
        parse_book(
            BookFormat::Epub,
            &base.join(name),
            &ParseOptions::default(),
            &AtomicBool::new(false),
            name,
        )
    };
    assert_eq!(run("corrupt.epub").unwrap_err().code, ErrorCode::BrokenEpub);
    assert_eq!(
        run("plain_zip.epub").unwrap_err().code,
        ErrorCode::BrokenEpub
    );
    assert_eq!(
        run("traversal.epub").unwrap_err().code,
        ErrorCode::BrokenEpub
    );
    assert_eq!(
        run("fixed_layout.epub").unwrap_err().code,
        ErrorCode::UnsupportedLayout
    );
    let missing = run("missing_chapter.epub").unwrap_err();
    assert_eq!(missing.code, ErrorCode::BrokenEpub);
    assert!(missing.detail.unwrap().contains("第 3 节"));
    let degraded = run("no_cover_no_toc.epub").unwrap();
    assert!(degraded.cover.is_none());
    let titles: Vec<_> = degraded
        .toc
        .iter()
        .map(|entry| entry.title.as_str())
        .collect();
    assert_eq!(titles, vec!["第一章 清晨", "第二章 雨后的石桥"]);
}

#[test]
fn epub_skips_image_only_spine_page_and_decodes_entities_once() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image-only-cover.epub");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

    let entries: [(&str, &[u8]); 4] = [
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ),
        (
            "content.opf",
            r#"<?xml version="1.0" encoding="utf-8"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>组合测试</dc:title><dc:identifier id="uid">urn:uuid:test</dc:identifier></metadata><manifest><item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/><item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="cover"/><itemref idref="chapter"/></spine></package>"#.as_bytes(),
        ),
        (
            "cover.xhtml",
            br#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><svg xmlns="http://www.w3.org/2000/svg"><image href="cover.jpg"/></svg></body></html>"#,
        ),
    ];
    for (name, bytes) in entries {
        zip.start_file(name, stored).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.start_file("chapter.xhtml", stored).unwrap();
    zip.write_all(
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><h1 id="start">第一章</h1><p>M&amp;M &mdash; 正文</p></body></html>"#.as_bytes(),
    )
    .unwrap();
    zip.finish().unwrap();

    let book = parse_book(
        BookFormat::Epub,
        &path,
        &ParseOptions::default(),
        &AtomicBool::new(false),
        "image-only-cover.epub",
    )
    .unwrap();
    assert_eq!(book.title, "组合测试");
    assert_eq!(book.sources.len(), 1);
    assert_eq!(book.sources[0].source_key, "chapter.xhtml");
    assert!(book
        .warnings
        .iter()
        .any(|warning| warning == "已跳过没有可显示正文的章节"));
    let text = book
        .blocks()
        .map(Block::canonical_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("第一章"));
    assert!(text.contains("M&M — 正文"));
}
