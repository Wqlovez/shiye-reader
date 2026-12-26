"""Generate small, self-authored reader fixtures used by automated tests.

Run from the repository root: python tools/make_fixtures.py
"""
from pathlib import Path
from zipfile import ZipFile, ZIP_STORED, ZIP_DEFLATED
import io
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures"


def png(size, color):
    buf = io.BytesIO()
    img = Image.new("RGB", size, color)
    # a few visual blocks make the generated cover/image more realistic
    for x in range(0, size[0], max(1, size[0] // 8)):
        for y in range(0, size[1], max(1, size[1] // 6)):
            img.putpixel((x, y), (240, 231, 211))
    img.save(buf, format="PNG")
    return buf.getvalue()


COVER = png((360, 520), (68, 108, 98))
BRIDGE = png((600, 400), (112, 138, 130))
FALLBACK = png((120, 120), (170, 140, 108))


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        data = data.encode("utf-8")
    path.write_bytes(data)


TXT_TEXT = """第一章 清晨

清晨的雨停下了。
窗外的青石路还留着水光。
走到桥头时，远处的钟刚好敲过六下。

我读到第三章的时候，仍然记得那阵雨声。

第二章 雨后的石桥

　　桥下停着一条小船，船篷上落满了细碎的白花。
Emoji 边界：甲😀乙，组合音标：e\u0301。

第三章 归途

最后一行没有换行符"""


def make_txt():
    write(ROOT / "txt" / "utf8_chapters.txt", TXT_TEXT)
    write(ROOT / "txt" / "gb18030_chapters.txt", TXT_TEXT.encode("gb18030"))
    write(ROOT / "txt" / "utf16le_chapters.txt", b"\xff\xfe" + TXT_TEXT.encode("utf-16le"))
    write(ROOT / "txt" / "utf16be_chapters.txt", b"\xfe\xff" + TXT_TEXT.encode("utf-16be"))
    write(ROOT / "txt" / "utf8_bom.txt", b"\xef\xbb\xbf" + "带 BOM 的标题\n\n正文。".encode("utf-8"))
    write(
        ROOT / "txt" / "whitespace_only.txt",
        "   \n\n\t\n   ",
    )
    write(ROOT / "txt" / "mixed_newlines.txt", "第一行\r\n第二行\r第三行\n\n末行")


MARKDOWN = """# 行走笔记

## 清单

- [x] 带水
- [ ] 带地图
  - 折叠地图

> 山高水长，慢慢走。

```rust
fn main() {
    println!("出发");
}
```

| 地点 | 用时 | 备注 |
| :--- | ---: | :---: |
| 石桥 | 20 分钟 | 雨后湿滑 |
| 山门 | 1 小时 | 带水 |

![路线图](images/route.png)
![远程图](https://example.com/never-fetched.png)
![内嵌图](data:image/png;base64,__INLINE_PNG__)

[回到开头](#行走笔记) 与 [脚注示例][^1]。

<img src="x" onerror="alert('never')"> **加粗** *斜体* ~~删除~~ `行内代码`

## 清单

重复标题用于锚点回归。

### 附录

[^1]: 这是脚注正文。

[未使用]: https://example.com
"""


def make_md():
    import base64
    inline = base64.b64encode(FALLBACK).decode("ascii")
    write(ROOT / "md" / "walking_notes.md", MARKDOWN.replace("__INLINE_PNG__", inline))
    # a missing local image can be bound at runtime in tests using this file
    route = ROOT / "md" / "images" / "route.png"
    write(route, FALLBACK)


CONTAINER = """<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"""


def xhtml(title, body):
    return f"""<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="zh-CN">
<head><title>{title}</title><link rel="stylesheet" href="../Styles/book.css"/></head>
<body>{body}</body>
</html>"""


def make_epub3(name="epub3.epub", with_cover=True, with_nav=True, fixed=False, missing_chapter=False):
    opf = f"""<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="pub-id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>江南日记</dc:title>
    <dc:creator>林溪</dc:creator>
    <dc:language>zh-CN</dc:language>
    <dc:identifier id="pub-id">urn:reader-test:epub3</dc:identifier>
    <meta property="dcterms:modified">2026-12-23T12:00:00Z</meta>
    {f'<meta property="rendition:layout">pre-paginated</meta>' if fixed else ''}
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="Text/part10.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="Text/part2.xhtml" media-type="application/xhtml+xml"/>
    <item id="notes" href="Notes/notes.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="Images/cover.png" media-type="image/png" properties="cover-image"/>
    <item id="bridge" href="Images/bridge.png" media-type="image/png"/>
    <item id="css" href="Styles/book.css" media-type="text/css"/>
    <item id="missing" href="Text/missing.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
    {'<itemref idref="missing"/>' if missing_chapter else ''}
    <itemref idref="notes" linear="no"/>
  </spine>
</package>"""
    nav = """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>目录</title></head>
<body>
  <nav epub:type="toc" id="toc">
    <h1>目录</h1>
    <ol>
      <li><a href="Text/part10.xhtml">第一章 清晨</a></li>
      <li><a href="Text/part2.xhtml#bridge">第二章 雨后的石桥</a>
        <ol><li><a href="Text/part2.xhtml#after-bridge">桥下的小船</a></li></ol>
      </li>
      <li><a href="Text/no-such.xhtml">失效目录项</a></li>
    </ol>
  </nav>
  <nav epub:type="landmarks"><ol><li><a href="Text/part10.xhtml">开始</a></li></ol></nav>
</body></html>"""
    ch1 = xhtml(
        "第一章 清晨",
        """<section id="start"><h1>第一章 清晨</h1>
<p id="p1">清晨的雨停下了。<em>窗外的青石路</em>还留着水光。走到桥头时，远处的钟刚好敲过六下。</p>
<p xml:lang="en">Hello <strong>world</strong>.<br/>Next line.</p>
<blockquote><p>雨声渐远，石桥如旧。</p></blockquote>
<ul><li>带水</li><li>带地图<ol><li>折叠地图</li></ol></li></ul>
<p><a href="part2.xhtml#bridge">跳到石桥</a> · <a href="../Notes/notes.xhtml#note1">脚注</a> · <a href="https://example.com/">外部链接</a></p>
<script>window.__evil = true;</script>
<p style="display:none">隐藏文字</p></section>""",
    )
    ch2 = xhtml(
        "第二章 雨后的石桥",
        """<section><h1 id="bridge">第二章 雨后的石桥</h1>
<p>桥下停着一条小船，船篷上落满了细碎的白花。</p>
<p><img src="../Images/bridge.png" alt="雨后的石桥" /></p>
<p id="after-bridge">过了桥，便是长满青苔的石阶。</p>
<table>
  <caption>行程记录</caption>
  <thead><tr><th>地点</th><th>时间</th></tr></thead>
  <tbody><tr><td>石桥</td><td>清晨</td></tr><tr><td>山门</td><td>正午</td></tr></tbody>
</table>
<pre><code class="language-js">const weather = "rain";
console.log(weather);</code></pre>
<hr/>
<p><a href="part10.xhtml#p1">回到第一章</a></p>
<p style="text-align:center">居中段落</p>
<p><img src="https://example.com/remote.png" alt="远程图" /></p>
<p><img src="../Images/no-such.png" alt="缺失图片" /></p>
</section>""",
    )
    notes = xhtml(
        "附注",
        """<section><h1>附注</h1><p id="note1">这是附注正文，不属于主文进度。</p>
<p><a href="../Text/part2.xhtml#bridge">回到石桥</a></p></section>""",
    )
    css = "p { color: red !important; background: url(http://evil.example/x); } .hidden { display:none }"
    book = {
        "mimetype": b"application/epub+zip",
        "META-INF/container.xml": CONTAINER,
        "OPS/book.opf": opf,
        "OPS/nav.xhtml": nav,
        "OPS/Text/part10.xhtml": ch1,
        "OPS/Text/part2.xhtml": ch2,
        "OPS/Notes/notes.xhtml": notes,
        "OPS/Images/bridge.png": BRIDGE,
        "OPS/Styles/book.css": css,
    }
    if with_cover:
        book["OPS/Images/cover.png"] = COVER
    else:
        book["OPS/book.opf"] = opf.replace(' properties="cover-image"', "")
    if not with_nav:
        book["OPS/book.opf"] = opf.replace(
            '<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>', ""
        )
        book.pop("OPS/nav.xhtml")
    target = ROOT / "epub" / name
    target.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(target, "w") as z:
        z.writestr("mimetype", b"application/epub+zip", compress_type=ZIP_STORED)
        for path, data in book.items():
            if path == "mimetype":
                continue
            z.writestr(path, data, compress_type=ZIP_DEFLATED)


def make_epub2():
    opf = """<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>旧时光</dc:title><dc:creator>沈青</dc:creator><dc:language>zh</dc:language>
    <dc:identifier id="uid">urn:reader-test:epub2</dc:identifier>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="a" href="Text/b.xhtml" media-type="application/xhtml+xml"/>
    <item id="b" href="Text/a.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover-img" href="Images/cover.png" media-type="image/png"/>
    <item id="pic" href="Images/pic.png" media-type="image/png"/>
  </manifest>
  <spine toc="ncx"><itemref idref="a"/><itemref idref="b"/></spine>
</package>"""
    ncx = """<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head><meta name="dtb:uid" content="urn:reader-test:epub2"/></head>
<docTitle><text>旧时光</text></docTitle>
<navMap>
  <navPoint id="np1" playOrder="1"><navLabel><text>第一章 旧站台</text></navLabel><content src="Text/b.xhtml#old"/></navPoint>
  <navPoint id="np2" playOrder="2"><navLabel><text>第二章 新雪</text></navLabel><content src="Text/a.xhtml"/></navPoint>
</navMap></ncx>"""
    a = xhtml("第一章 旧站台", """<h1 id="old">第一章 旧站台</h1><p>旧站台上的风，带着煤烟的味道。</p>
<p><img src="../Images/pic.png" alt="旧站台"/></p>""")
    b = xhtml("第二章 新雪", """<h1>第二章 新雪</h1><p>新雪覆盖了远山。</p>""")
    target = ROOT / "epub" / "epub2.epub"
    target.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(target, "w") as z:
        z.writestr("mimetype", b"application/epub+zip", compress_type=ZIP_STORED)
        z.writestr("META-INF/container.xml", CONTAINER, compress_type=ZIP_DEFLATED)
        z.writestr("OPS/book.opf", opf, compress_type=ZIP_DEFLATED)
        z.writestr("OPS/toc.ncx", ncx, compress_type=ZIP_DEFLATED)
        # Intentionally misleading filenames: spine/NCX order, not lexical
        # filenames, must drive the reading sequence.
        z.writestr("OPS/Text/b.xhtml", a, compress_type=ZIP_DEFLATED)
        z.writestr("OPS/Text/a.xhtml", b, compress_type=ZIP_DEFLATED)
        z.writestr("OPS/Images/cover.png", COVER, compress_type=ZIP_DEFLATED)
        z.writestr("OPS/Images/pic.png", BRIDGE, compress_type=ZIP_DEFLATED)


def make_bad_epubs():
    write(ROOT / "epub" / "corrupt.epub", b"this is not a zip archive")
    make_epub3("fixed_layout.epub", fixed=True)
    make_epub3("missing_chapter.epub", missing_chapter=True)
    make_epub3("no_cover_no_toc.epub", with_cover=False, with_nav=False)
    # a plain ZIP must not pass as EPUB
    target = ROOT / "epub" / "plain_zip.epub"
    with ZipFile(target, "w") as z:
        z.writestr("hello.txt", "not an epub")
    # an EPUB with traversal entry (rejected before any extraction)
    target = ROOT / "epub" / "traversal.epub"
    with ZipFile(target, "w") as z:
        z.writestr("mimetype", "application/epub+zip")
        z.writestr("META-INF/container.xml", CONTAINER)
        z.writestr("../escape.txt", "bad")


def main():
    make_txt()
    make_md()
    make_epub3()
    make_epub2()
    make_bad_epubs()
    print("fixtures generated under", ROOT)


if __name__ == "__main__":
    main()
