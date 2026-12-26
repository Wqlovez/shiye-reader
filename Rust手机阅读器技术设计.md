# Rust 手机阅读器技术设计

**文档版本 1.1 · 2026-12-24 · 拾页 · 面向产品、设计、开发与测试**

用户在书架点一次「导入」，从手机选中一本书。导入成功后直接看到正文。下次点书名回到上次读到的那句话，即使中间改过字号、切换过深色模式，或移动了原文件。

**项目现状**。拾页 Android 0.1.0 使用 Rust、Tauri 2 和 Leptos，已支持离线导入 Markdown、TXT、EPUB，当前三种格式均为纵向连续滚动。已实现能力和构建记录见 [项目说明](./README.md)。本文保留原有设计目标，iOS 与尚未完成的验收项仍属规划。

**1.1 新增设计，待实现**。阅读 EPUB 或 TXT 时，打开「排版 → 阅读方式」即可在「连续滚动」和「左右翻页」之间切换。切换后仍能看到原来读到的句子。默认继续滚动，EPUB 与 TXT 共用上次的选择，Markdown 始终滚动。无需重新导入或重建索引。

| 想了解的内容 | 对应章节 |
| --- | --- |
| 首版做什么，如何判断做完 | [1 产品范围与验收口径](#1-产品范围与验收口径) · [2 开源项目借鉴](#2-开源项目借鉴) |
| 用户在手机上看到什么 | [3 界面与交互](#3-界面与交互) |
| EPUB 和 TXT 如何切换阅读方式 | [操作与手势](#34-阅读方式与手势) · [分页与切换](#74-左右翻页与模式切换) · [偏好兼容](#84-阅读方式偏好) · [专项验收](#114-翻页与滚动专项验收) |
| Rust 如何承担主要开发工作 | [4 架构与技术选型](#4-架构与技术选型) · [5 文件导入与一致性](#5-文件导入与一致性) |
| 三类文件如何显示、如何续读 | [6 格式解析](#6-格式解析) · [7 渲染与阅读位置](#7-渲染与阅读位置) |
| 如何落库和联调 | [8 本地存储](#8-本地存储) · [9 应用接口](#9-应用接口) |
| 如何保证稳定和交付 | [10 安全与异常处理](#10-安全与异常处理) · [11 测试与验收](#11-测试与验收) · [12 工程实施与发布](#12-工程实施与发布) |

## 1 产品范围与验收口径

### 1.1 首版边界

| 项目 | 首版交付 | 本轮范围之外 |
| --- | --- | --- |
| 平台 | Android 10 及以上手机为建议测试起点，横竖屏、自适应安全区 | iOS 16.4 及以上作为后续验证目标，平板专属布局和桌面发行另议 |
| 导入 | 系统文件选择器、单本导入、格式校验、同格式内容去重、取消与重试 | 扫描整机、批量导入、网络书源 |
| 书架 | 最近阅读排序、书名筛选、格式和进度、移除本地副本 | 账号、同步、社交、推荐流 |
| 阅读 | 三种格式均支持连续滚动、目录跳转、书内链接与返回、系统选字复制和自动续读。1.1 计划为 EPUB、TXT 增加左右翻页 | Markdown 分页、纸张卷曲动画、自动翻页、朗读、翻译、全文检索、批注与书签 |
| 排版 | 字号、行距、左右边距、系统或衬线字体、日间、纸色、夜间 | 下载字体、用户脚本、自定义样式表 |
| 数据 | 应用私有目录保存原件副本，SQLite 保存书架、索引和阅读状态，全程可离线 | 自建服务器、上传书籍、跨端进度同步 |

平台下限取决于系统 WebView、WebAssembly 和文件选择器的实测结果。首版优先跑通 Android，原因是当前工程位于 Windows 环境，iOS 构建需要另备 macOS 和 Xcode。详见 [Tauri 环境要求](https://v2.tauri.app/start/prerequisites/)。

### 1.2 怎样才算正常显示

| 文件 | 必须看见的内容 | 可接受的降级 | 不通过的表现 |
| --- | --- | --- | --- |
| `.md` | 标题层级、段落、强调、引用、列表、任务框、代码、表格、脚注和可访问图片 | 未授权的相对图片展示替代文字和「选择图片」，远程图片默认离线占位 | 整篇显示源码、代码缩进消失、宽表把整页撑出屏幕 |
| `.txt` | 中英文、原始换行、段首空格、空行和末尾内容，支持常见中文编码 | 不能可靠判断编码时显示预览和手动选择，无法识别章节时仍可阅读全文 | 静默保存乱码、截断超长行、识别章节时丢掉正文 |
| `.epub` | 无 DRM 的 EPUB 2/3 可重排图文书，按出版物阅读顺序显示正文，提供封面、目录、图片和内部跳转 | 无封面生成书封，目录损坏时由正文重建，非关键图片缺失时局部占位 | 只显示第一章、按文件名排序、漏章、出现可执行内容或白屏 |

按扩展名忽略大小写，首版不扩展至 PDF、MOBI、Word、独立 HTML 等格式。EPUB 首版以横排图文为主，不承诺固定版式、竖排还原、交互脚本、音视频、数学公式或出版社全部 CSS 的等效显示。若主要内容依赖未支持的特性，明确告知原因，不能把空白文档标为成功。

### 1.3 用同一本书走完整个流程

1. 飞行模式下从本机选择文件，书架显示导入进度。只有校验与索引完成才写入正式书架并打开。
2. 通过目录跳到中间位置，滚动至某段，调大字号，切换夜间模式，首个可见句子仍在视口内。
   EPUB、TXT 另需在该段切到左右翻页，左滑一页再右滑返回，然后切回滚动。核对原句仍可见、正文没有跳段。再切至翻页后退出，验证重开时的方式和位置。
3. 返回书架，移走手机文件管理器中的原件，结束应用进程。重新启动，点书名可继续阅读。
4. 再次选择相同内容的同格式文件，提示「已在书架」，允许继续阅读，保留原进度。
5. 选择「从书架移除」并确认，只删除应用中的副本和阅读记录。外部原件始终不被修改。

## 2 开源项目借鉴

下表是查阅 GitHub 仓库时显示的约数，Star 会变化。选择项目时重点看与本需求直接相关的功能和可验证的工程做法。

| 项目 | Star 约数 | 可借鉴的实际做法 | 本项目的取舍 |
| --- | ---: | --- | --- |
| [Readest](https://github.com/Readest/readest) | 27.6k | 使用 Tauri 2 覆盖移动端，支持 EPUB、TXT、Markdown 和滚动阅读 | 共用移动端容器与阅读视图，把格式差异留在 Rust 解析层。界面选 Rust/WASM，避免另建一套业务模型 |
| [KOReader](https://github.com/koreader/koreader) | 32k | 支持细调页边距、行距、字体和排版 | 阅读中常用的几个设置放在同一张底部面板，实时预览 |
| [Koodo Reader](https://github.com/koodo-reader/koodo-reader) | 29.3k | 有书库管理、连续滚动、夜间模式和主题设置 | 书架承担唯一首页，阅读页把控件收起，当前进度只显示一处 |

仅借鉴公开的产品思路。界面、图标和实现独立设计。若后续引入代码或素材，逐项记录来源、版本和许可证并审查分发条件。选型和测试以官方规范、实际设备与项目样本为准。

## 3 界面与交互

### 3.1 两个主页面

首屏留给书籍。顶部只有「书架」、搜索和导入，页内按最近阅读时间排序。最后读过的书排第一，点击整行即可继续。首次使用时以一段简短提示和一个按钮代替空列表，隐藏重复的顶部导入入口。无底部标签栏。

```text
书架 · 有书                         阅读 · 轻触后显示工具栏

  书架              搜索  ＋ 导入       ‹  江南日记                 更多

  ┌────┐  江南日记            ⋯          第三章  雨后的石桥
  │书封│  第三章 雨后的石桥
  └────┘  EPUB   ━━━────  42%          清晨的雨停下了。窗外的青石
                                       路还留着水光。走到桥头时，
  ┌────┐  Rust 学习笔记        ⋯        远处的钟刚好敲过六下。
  │ MD │  模式匹配
  └────┘  MD  ·  12%                   桥下停着一条小船，船篷上落
                                       满了细碎的白花。
  ┌────┐  山中来信            ⋯
  │TXT │  尚未开始                       目录        42%         Aa 排版
  └────┘  TXT
```

- **书架**。封面建议 52 × 72，保留原图比例。无封面时根据书籍 ID 选择低饱和底色，排两行书名。标题最多两行，副标题优先显示当前章节，缺失时显示作者或阅读状态。只有最近读过的书显示完整进度条，其余使用百分比。搜索忽略英文字母大小写，清空搜索恢复原列表位置。
- **阅读**。打开时仅展示正文与低干扰的进度提示。轻触空白或未选中的普通正文显示工具栏，再次轻触隐藏。栏位覆盖预留的安全边缘，不因显隐改变正文宽度。滑动、长按选字、点击链接和操作表格不触发显隐。
- **目录**。底部抽屉可展开到全屏，初始滚至当前项并高亮，层级以缩进体现。点击后先定位目标，再关闭面板。书内跳转保留「回到刚才」入口，适合阅读脚注。
- **排版**。面板上方保留真实正文预览。EPUB、TXT 在预览和主题之间增加「阅读方式」，其余依次为主题、字号、行距、边距与字体。选项即时生效，提供「恢复默认」。只保存一份全局偏好。
- **返回**。先关对话框和底部面板，再退出选择或搜索。阅读页的系统返回与顶部返回均保存进度、回到书架。脚注返回使用独立入口，避免返回键反复跳章。
- **更多**。书架行菜单提供详情和移除。阅读页更多菜单对 TXT、MD 提供「更改编码」。移除前显示书名及「会删除本机副本和阅读进度，原文件保留」，默认焦点为取消。

### 3.2 视觉规格

下表数字使用 CSS 逻辑像素。正文由相对单位和系统缩放共同决定，触控区域按设备实测复核。

| 元素 | 建议值 | 行为 |
| --- | --- | --- |
| 网格 | 4 为基本单位，书架两侧 20，行内间距 12，分隔留白 16 | 依靠留白区分书目，避免整屏卡片与阴影 |
| 文字 | 书架大标题 28/36，书名 17/24，辅助字 14/20 | 系统中文无衬线字体，正文可切换系统衬线，缺字回退 |
| 正文 | 默认 19，调节 14～32，行高默认 1.75，可选 1.5 / 1.75 / 2.0 | 左右边距 16 / 24 / 32，默认 24，横屏正文居中，最大宽度 40em |
| 操作 | 图标 22～24，热区至少 48 × 48，圆角 12 | 底部面板避开手势条，窄屏和大字时允许控件换行 |
| 动效 | 面板进入约 180 ms，工具栏淡入约 120 ms | 遵循系统减少动态效果偏好，滚动中不用过渡动画 |

| 主题 | 背景 | 正文 | 次要文字 | 强调色 |
| --- | --- | --- | --- | --- |
| 日间 | `#FAFAF8` | `#222621` | `#606962` | `#236653` |
| 纸色 | `#F5EEDC` | `#382F26` | `#716354` | `#70512D` |
| 夜间 | `#161918` | `#E3E6E1` | `#A5B0A9` | `#8ECFB5` |

首次跟随系统明暗，用户可手动选三种主题或恢复跟随。正文和辅助文字在对应背景上的对比度目标至少 4.5∶1，参照 [WCAG 对比度说明](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)。链接带下划线，当前目录项同时有文字标识。控件带可朗读名称，标题使用正确层级，打开面板后管理焦点，关闭时回到触发控件。读屏开启时提供始终可达的「阅读菜单」按钮。

### 3.3 关键状态文案

| 场景 | 文案 | 可执行操作 |
| --- | --- | --- |
| 空书架 | 还没有书。导入一本，随时接着读。 | 导入文件，下方小字说明 MD、TXT、EPUB |
| 搜索无匹配 | 没有找到这本书 | 清空搜索 |
| 首次导入较慢 | 正在整理章节… | 显示阶段和可用进度，允许取消 |
| 疑似乱码 | 这段文字显示正常吗？ | 切换编码查看同一段，确认后导入 |
| 资源缺失 | 图片暂时无法显示 | 显示替代文字，MD 本地引用可手动补图 |
| 保存失败 | 阅读进度尚未保存 | 保留本次位置，提供重试和空间提示 |

### 3.4 阅读方式与手势

轻触正文唤出阅读工具栏，点右下角「排版」。沿用现有底部面板，在预览下方增加一组二选一按钮。选中后保持面板打开，完成排版后再更新选中态和偏好。「完成」只关闭面板。小屏或横屏时中间内容区可滚动，底部操作始终可达。

```text
排版                              关闭
预览     清晨的雨停下了。窗外……

阅读方式
┌──────────────┬──────────────┐
│   连续滚动   │  ✓ 左右翻页  │
└──────────────┴──────────────┘
左滑下一页，右滑上一页。适用于 EPUB 和 TXT。

主题     跟随    日间    纸色    夜间
字号、行距、左右边距、字体……

      恢复默认             完成
```

| 操作 | 连续滚动 | 左右翻页 |
| --- | --- | --- |
| 上下滑动 | 保留系统惯性滚动 | 正文固定在一屏，纵向手势不翻页 |
| 向左滑 / 向右滑 | 不触发翻页 | 下一页 / 上一页，一次手势最多一页。横竖屏方向一致 |
| 轻触普通正文 | 显示或隐藏工具栏 | 同样只切换工具栏，保留现有单击习惯 |
| 工具栏可见 | 保留「目录 · 进度 · 排版」 | 在进度两侧提供可朗读的「上一页」「下一页」按钮，窄屏分两行，仍只显示一个全书百分比 |
| 到达首尾 | 到边界停止 | 禁用对应按钮，继续滑动轻提示「已是第一页」或「已到正文末尾」，不循环、不退出 |

**手势判定**。只在翻页模式的正文区域处理单指手势。建议移动超过 10 个 CSS 像素且横向距离至少为纵向的 1.5 倍时锁定方向。松手时横向距离达到正文宽度的 18% 才翻页，未达到则保持原页。确认是拖动后抑制这次合成点击，防止工具栏闪现。多指、长按选字、已有选区或 `pointercancel` 均取消本次翻页。阈值待 Android 真机调试。

**手势优先级**。屏幕左右边缘各预留约 24 个 CSS 像素给系统返回手势，遵循现有 Android 返回流程。弹层、目录、排版面板、大图、链接、脚注、按钮以及 `.table-scroll`、`.code-block` 内开始的操作由原控件处理，不向正文移交。滑动识别只绑定正文，禁止全局拦截触摸。读屏用户可从「阅读菜单」进入工具栏逐页操作，选项需标明选中状态。

## 4 架构与技术选型

### 4.1 一个内核，一套阅读界面

原生 Rust 负责文件校验、格式解析、索引、去重、持久化和资源访问。Leptos 用 Rust 编写组件与状态，编译为 WebAssembly，在系统 WebView 内由 HTML 和 CSS 负责文字排版、选区、换行和滚动。只在文件授权、生命周期和系统目录等边界使用 Kotlin / Swift。前端只接收已验证的结构化数据。

```mermaid
flowchart TB
    UI["Leptos · 书架 / 阅读 / 面板"] -->|"类型化命令"| App["Tauri 2 · Rust 应用服务"]
    App -->|"选择文件和复制"| OS["移动端插件 · Kotlin / Swift"]
    OS -->|"暂存完成通知"| App
    App --> Import["Rust 导入任务"]
    Import --> Adapters["TXT / Markdown / EPUB 适配器"]
    Adapters --> Blocks["结构化正文、目录、资源索引"]
    Blocks --> Store[("私有书库 + SQLite")]
    App --> Read["Rust 阅读服务"]
    Read --> Store
    Read -->|"可见内容块与按需图片"| UI
```

**选型依据**。三种格式都需要可靠的中文换行和选字复制，Markdown 与 EPUB 还需要表格和图片排版。系统 WebView 提供这类基础能力，Rust 可集中处理格式语义和阅读状态。两个平台共用界面组件。第一个原型要验证 WASM 启动、数据传输成本、不同 WebView 的排版差异和长文内存占用。

**备选方案**。若真机上连续滚动或无障碍体验达不到第 11 节目标，先分别检查解析、传输和布局。确认瓶颈属于视图层后，可将视图替换为原生组件，通过 [UniFFI](https://mozilla.github.io/uniffi-rs/latest/) 复用 Rust 服务。内核不依赖 Tauri、DOM 或平台路径，便于做这项对比。

### 4.2 依赖与职责

| 层 | 推荐技术 | 职责及选型依据 |
| --- | --- | --- |
| 宿主 | [Tauri 2](https://v2.tauri.app/develop/) · [移动插件](https://v2.tauri.app/develop/plugins/develop-mobile/) | 窗口、移动生命周期、命令路由、系统能力封装 |
| 视图 | [Leptos CSR + Trunk](https://v2.tauri.app/start/frontend/leptos/) · [web-sys](https://docs.rs/web-sys/latest/web_sys/struct.Range.html) | 客户端渲染、DOM 测量、选区和滚动。无需 SSR 和常驻 HTTP 服务 |
| 文本 | [encoding_rs](https://docs.rs/encoding_rs/latest/encoding_rs/) · [chardetng](https://docs.rs/chardetng/latest/chardetng/) · [unicode-segmentation](https://docs.rs/unicode-segmentation/latest/unicode_segmentation/) | 增量转码、候选编码判断、按字素边界切分 |
| Markdown | [pulldown-cmark](https://docs.rs/pulldown-cmark/latest/pulldown_cmark/struct.Options.html) | 消费语法事件生成正文结构，显式开启所需扩展 |
| EPUB | [zip](https://docs.rs/zip/latest/zip/read/struct.ZipArchive.html) · [quick-xml](https://docs.rs/quick-xml/latest/quick_xml/) · [cssparser](https://docs.rs/cssparser/latest/cssparser/) | 按条目读 ZIP，用命名空间感知的 XML 解析器读取各级清单和 XHTML，解析受限样式 |
| 存储 | [rusqlite](https://docs.rs/rusqlite/latest/rusqlite/) · [sha2](https://docs.rs/sha2/latest/sha2/) | SQLite 事务与只读索引，原文件字节流计算 SHA-256 用于同格式去重 |
| 资源 | [image](https://docs.rs/image/latest/image/struct.Limits.html) | 按允许类型检查尺寸、限制解码、生成缩略图和阅读图 |
| 共享契约 | [Serde](https://docs.rs/serde/latest/serde/) · [thiserror](https://docs.rs/thiserror/latest/thiserror/) | 类型序列化、内部错误归类。界面按稳定错误码显示本地化文案 |

建项时锁定实际联调通过的版本，提交 `Cargo.lock` 和工具链版本。Tauri 的 Leptos 示例标明其适配版本，搭建时以配套模板和编译测试为准。仅原生目标依赖 SQLite、解压和平台 SDK，WASM 目标只引入共享类型与视图依赖。

### 4.3 建议目录

```text
reader/
├── Cargo.toml                 # workspace，统一依赖与构建配置
├── Cargo.lock
├── crates/
│   ├── reader-model/          # Book、Block、Locator、命令 DTO
│   ├── reader-formats/        # text、markdown、epub、资源校验
│   ├── reader-store/          # 目录管理、SQLite、迁移、恢复
│   └── reader-core/           # 导入、打开书籍、进度与任务调度
├── ui/                        # Leptos CSR、Trunk.toml、CSS、图标
├── src-tauri/                 # 应用入口、命令、能力清单、移动工程
├── plugins/document-access/   # Android / iOS 文件与生命周期适配
└── tests/fixtures/            # 自制样本、期望正文、目录、定位点
```

依赖方向为 `ui → reader-model`，`src-tauri → reader-core → reader-formats / reader-store → reader-model`。平台通过 trait 注入导入文件与应用目录。每个解析器只接收受限数据源、解析选项、取消标记和索引写入器，可直接在桌面跑样本测试。

### 4.4 Rust 解析器边界

三个适配器都实现 `BookParser`。以下接口草案省略领域类型定义，说明调用方如何约束输入、取消任务并接收增量结果。

```rust
use std::io::{Read, Seek};
use std::sync::atomic::AtomicBool;

pub trait BookInput: Read + Seek {}
impl<T: Read + Seek> BookInput for T {}

pub trait IndexSink {
    fn push(&mut self, event: IndexEvent) -> Result<(), ImportError>;
}

pub trait BookParser: Send + Sync {
    fn parse(
        &self,
        source: &mut dyn BookInput,
        options: &ParseOptions,
        cancelled: &AtomicBool,
        sink: &mut dyn IndexSink,
    ) -> Result<BookMetadata, ImportError>;
}
```

`source` 是已复制的只读副本，因而可随机访问。`ParseOptions` 包含编码和资源预算。`IndexEvent` 依次描述来源、正文块、目录、跳转目标和资源声明。写入器负责分包、累计进度单位和数据库事务。解析器定期读取取消标记，写入失败时立即向上传递错误。导入服务收到元数据并完成引用校验后才提交。单元测试可以用内存游标和收集事件的测试替身覆盖完整解析路径。

## 5 文件导入与一致性

### 5.1 跨平台选取文件

| 平台 | 实现路径 | 必须实测 |
| --- | --- | --- |
| Android | 用 [系统文档选择器](https://developer.android.com/training/data-storage/shared/documents-files) 发起 `ACTION_OPEN_DOCUMENT`，经 [ContentResolver.openInputStream](https://developer.android.com/reference/android/content/ContentResolver) 读取 `content://`。由原生插件分块复制到任务目录 | 文件名含中文、云盘提供者、无长度、不能 seek、取消、授权过期、后台切换 |
| iOS | 用 [UIDocumentPickerViewController](https://developer.apple.com/documentation/uikit/uidocumentpickerviewcontroller) 打开文档，按 [安全作用域 URL](https://developer.apple.com/documentation/foundation/nsurl/) 规则成对获取和释放访问权，通过 [NSFileCoordinator](https://developer.apple.com/documentation/foundation/nsfilecoordinator) 协调读取并复制 | 本机文件、iCloud 占位文件、下载失败、撤销授权、切后台 |

[Tauri 文件选择器](https://v2.tauri.app/plugin/dialog/) 的移动端返回值具有平台差异。本方案把选择与受限复制放在同一插件内，业务层收到 `job_id`、显示名、实际大小和类型提示。暂存目标由原生 Rust 预分配，前端不能指定路径。选取期间只请求用户选择的单个文件，不申请整机存储权限。云盘文件首次下载由系统提供者执行，离线承诺从副本导入完成开始。

优先筛选 `text/markdown`、`text/plain` 和 `application/epub+zip` 及对应扩展名。部分提供者把 MD 或 EPUB 标为通用二进制，可通过「显示所有文件」重新选择，再由 Rust 校验。缺少可用后缀时，合格的 EPUB 可由容器结构识别，确属文本的文件让用户在 TXT 和 Markdown 之间选择。

### 5.2 导入任务

```mermaid
stateDiagram-v2
    [*] --> Picking
    Picking --> Copying
    Copying --> Checking
    Checking --> Existing: 同格式同摘要
    Checking --> Preview: 文本编码不确定
    Preview --> Indexing: 确认编码
    Checking --> Indexing: 校验通过
    Indexing --> Committing
    Committing --> Ready
    Existing --> [*]
    Ready --> [*]
```

图中为正常路径。`Committing` 前任一阶段可转为 `Cancelled`，任一阶段发生不可恢复错误进入 `Failed`。提交开始后短暂禁用取消，进程重启按下述规则恢复。

1. **暂存**。原生插件每次读 64 KiB，按实际累计字节执行文件上限，先写 `staging/<job_id>/source.part`，完成并关闭后改名为 `source`。长度未知显示已复制字节数。进度事件最多每秒 5 次。
2. **判型和去重**。Rust 流式读取副本计算摘要。对扩展名、MIME 和结构做交叉核对，识别明显的二进制、伪装 ZIP 和空白文本。MD 和 TXT 的字节内容可能完全一样，尊重用户选择的语义。去重键为 `(format, sha256)`，同名不同内容保留两本。
3. **构建索引**。解析器在暂存目录生成 `rev-1/index.db`、封面缩略图和必要的内嵌资源。边解析边写，检查任务取消、剩余空间与展开上限。只有至少一处有效正文，且所有必需的正文资源可读，才允许进入提交阶段。
4. **提交**。先提交并关闭索引库，确保持久化的索引不依赖未合并的 WAL 文件。将暂存目录在同一文件系统内重命名为 `books/<book_id>`，再事务写入书架库。冲突时返回已有书籍 ID，移除本次未采用的副本。提交成功才发出 `Ready` 并打开首屏。
5. **恢复**。文件重命名与数据库事务分开执行。启动时在无活动任务的前提下清理中断的暂存任务，核对书架和书籍目录。未登记目录先隔离并复核，避免误删。书架有记录但索引损坏时从副本重建，原件也缺失时提示重新关联相同摘要的文件并保留进度。
6. **移除**。确认后关闭阅读会话，在书架库单个事务内删除书籍记录、关联状态并登记清理任务。事务成功后删除指定私有目录，失败时下次启动继续。任何清理都不能使用外部 URI 或用户提供的相对路径。

同时只运行一个导入任务。文件复制和 CPU 解析在后台执行，主线程只处理系统选择器和界面更新。一个 SQLite 写入队列串行处理书架修改。读取正文使用独立只读连接，进度保存无需等待一本大书解析完毕。

## 6 格式解析

### 6.1 三种格式共用的输出

每本书生成一条有序正文流、一棵目录树、一个跳转目标表和一张资源表。定义如下。

| 对象 | 约定 | 示例 |
| --- | --- | --- |
| `Source` | 原始逻辑文档，保留稳定来源键 | 文本使用 `main`，EPUB 使用规范化包内路径 |
| `Block` | 独立排版的语义单元，全书从 0 连续编号 | 标题、段落、引用、列表项、代码块、表格、分隔线、图片 |
| `Inline` | 块内有序内容，可嵌套静态样式 | 文本、强调、行内代码、换行、链接、脚注引用、行内图片 |
| `Target` | 来源键和片段 ID 映射到正文位置 | `Text/c03.xhtml#bridge` 指向第 128 块中的特定字符 |
| `TocEntry` | 有序条目含层级、标题和跳转目标 | 第三章与其小节可指向同一 XHTML 的不同位置 |
| `Chunk` | 为存储和界面传输打包的一组连续块 | 同一章可分多个包，一个包不能跨来源文档 |
| `Resource` | 内部资源 ID 和受限读取方式 | 包内 JPEG、已验证的 MD 内嵌 PNG、本机手动补图 |

**区分目录、正文与传输包。** 目录是供人选择的标题，正文决定阅读顺序，传输包只影响性能。改变包大小不应改变目录、阅读顺序和定位结果。所有编号都由内核分配，文件里的标识符仅作为映射键。

### 6.2 TXT 与 Markdown 的共同解码

1. 先探测 BOM，优先识别 UTF-8、UTF-16LE 和 UTF-16BE，避免把 UTF-16 的零字节误判为二进制。无 BOM 文件先做严格 UTF-8 流式校验，检查跨缓冲区的多字节序列。对无 BOM 但疑似 UTF-16 的文本提供手动预览。
2. 严格 UTF-8 失败时，使用 `chardetng` 提供候选，优先让中文用户比较 GB18030、GBK、Big5。候选存在歧义、产生替换字符或异常控制字符比例高时，显示开头与中段各一小段预览，允许改选。候选判断没有可靠的百分比时不显示虚构置信度。
3. 确认后用同一增量解码器完成整本转码。只去掉文件开头的 BOM，将 CRLF 和孤立 CR 统一为 LF，保留源文件副本。流结束时刷新解码器，处理被切开的 CRLF 和最后一行。无有效文字或可渲染内容时返回 `EMPTY_CONTENT`。
4. 用户发现乱码可在阅读页重新选择编码。先生成新版本索引并预览，确认后再切换版本和迁移阅读位置。失败或取消继续使用旧版本。记录所选编码，重启后无需再次猜测。

### 6.3 TXT

- 一行作为一个基础段落，空行显式保留，使用 `white-space: pre-wrap`，长串允许在视口边缘断行。不要对正文整体 `trim()`，不要强行增加首行缩进。文本中的 `<div>`、`#` 和链接均按普通字符显示。
- 按行匹配独立、短小的章节标题。例如「第一章 雨后的石桥」「第12回」「卷三」「Chapter 8」「序言」。仅对识别副本去除首尾空格。限制候选行长度为 64 个字素，明确排除「我读到第三章的时候」等正文。孤立且不确定的匹配按普通段落处理。
- 首章之前的文字保留在「开篇」。未识别出标题时，短文显示「全文」，长文每约 2 万个字素在下一自然段生成「位置 1」「位置 2」等导航点。若整本只有一个超长段落，使用安全分片边界。
- 解码过程中限制单行缓冲，超过约 4,096 个字素就按字素边界拆片，记录 `continuation`。相邻片段视觉上连写，不插入空格或换行。段落最末一片才有段后距。

### 6.4 Markdown

基线是 [CommonMark](https://spec.commonmark.org/0.31.2/)，另开启表格、删除线、任务列表和脚注。使用 `pulldown-cmark` 解析整份受大小限制的 UTF-8 文档，按事件栈生成块。先按字节截段会破坏跨段代码围栏、引用链接、表格和脚注定义，因此在语法解析之后分包。

| 输入 | 显示及导航规则 |
| --- | --- |
| ATX / Setext 标题 | 保留 H1～H6 层级并建目录。首个 H1 作为候选书名，否则使用文件名。重复标题按出现顺序追加 `-1`、`-2` 后缀 |
| 普通段落和列表 | 按语法处理软、硬换行，保留缩进层级与有序列表起始值。任务框只读。引用用左侧细线和留白区分 |
| 围栏和行内代码 | 原样保留缩进和换行，等宽字体。代码块内部横滚，长行不撑宽正文。语言标识只显示为文字 |
| 表格 | 表头有语义，单元格允许换行。过宽时表格独立横滚。超长表按行分片，续片重复视觉表头，重复部分不计入进度 |
| 链接与脚注 | 书内片段和脚注解析为 `Target`，保留返回点。外部地址只允许用户复制。原始 HTML 作为转义文本展示，不挂载为 DOM |
| 图片 | 校验内嵌位图。相对路径引用优先查找用户已授权的附件映射，找不到时显示 alt 和「选择图片」。远程图不发请求 |

单独选择 `笔记.md` 时，系统不一定授予 `images/图1.png` 的访问权。首版提供逐图补齐，点占位后用户选择对应图片，验证格式和像素后复制到私有目录，以 `(book_id, 规范化相对引用)` 绑定。书内同引用一次补齐，跨书不复用授权。图片仅是文内附件，不作为独立书籍导入。拒绝绝对路径、越界路径和任意本地文件链接。

**回归样本。** 下列内容应出现两级目录、只读任务框、可横滚的代码区以及一个可补图的占位。点击「回到开头」应定位到标题。

````markdown
# 行走笔记
## 清单
- [x] 带水
- [ ] 带地图

```rust
fn main() {
    println!("出发");
}
```

![路线图](images/route.png)
[回到开头](#行走笔记)
````

### 6.5 EPUB

依据 [EPUB 3.3](https://www.w3.org/TR/epub-33/)、[EPUB 2 OPF](https://idpf.org/epub/20/spec/OPF_2.0_latest.htm) 和 [EPUB 阅读系统规范](https://www.w3.org/TR/epub-rs-33/) 设计常见图文子集。首版不宣称完整规范符合性。

| 步骤 | 处理 | 失败或缺失时 |
| --- | --- | --- |
| 1. 检查容器 | 先执行第 10 节限额，再验证 ZIP、根目录 `mimetype` 内容和 `META-INF/container.xml` | 一般 ZIP 不作为 EPUB。容器缺失或不可解析则指出文件损坏 |
| 2. 定位包文档 | 从 `rootfile@full-path` 查找 OPF。解析包版本、书名、作者、语言、标识符、布局属性和 `manifest` | 多个 rendition 选择首个可支持的版本。书名缺失取文件名。仅有固定版式则提示不支持 |
| 3. 确定正文 | 按 `spine/itemref` 依次解析 `idref → manifest.item → href`。可处理的 fallback 链须检测环。对 `linear="no"` 建辅助文档入口 | 主阅读顺序中有无法读取的章节，导入失败并说明章节。辅助资源缺失只影响该链接 |
| 4. 读取目录 | EPUB 3 首选带 `nav` 属性的文档，提取 `epub:type="toc"` 的嵌套列表。EPUB 2 按 `spine@toc` 查找 NCX，遍历 `navMap` | 丢弃无效条目并记录提示。无有效目录时依次使用正文标题、按 spine 编号的章节名 |
| 5. 正文转换 | 解析 XHTML 的 `body`，保留段落、标题、列表、引用、表格、图片、图注、强调、上下标、代码和脚注。建立 `id` 和兼容锚点映射 | 未识别的普通容器保留可读子节点，活动内容整个跳过。只剩不可读对象时报告不支持 |
| 6. 资源与封面 | EPUB 3 查 `cover-image`，EPUB 2 查 `meta name="cover"` 对应项，兼容封面页中引用的位图。正文图片按需解码 | 缺封面生成文字书封，损坏或不支持的单图显示替代文字。纯 SVG 包裹的单张本地位图可单独提取 |
| 7. 完整性 | 二次解析前向引用，确认主文档计数、有效章节、跳转目标和可读的首尾内容 | 无法解析的片段可跳到目标章开头并提示。整章缺失不能静默跳过 |

**路径解析示例。** 假设 OPF 是 `OPS/book.opf`，某个 `item` 的 `href` 是 `Text/c3.xhtml`。此章中的 `../Images/雨.png` 应定位到 `OPS/Images/雨.png`。若目录文件是 `OPS/Nav/toc.xhtml`，其中的 `../Text/c3.xhtml#bridge` 应跳到第三章的 `bridge` 锚点。每个引用以它所在的文件为基准，保留大小写，路径与片段分别解码，拒绝逃逸到包外的结果。

**正文和附注。** 主文档按 spine 排序，目录只负责导航。`linear="no"` 或仅通过链接引用的附注按需打开，保留主文档返回点，不计入整书进度。主文档中重复出现相同资源时保留各次出现的顺序号，同文档内跳转优先当前实例。

**排版保真。** 首版采用阅读器样式。用 `cssparser` 读取受限的行内样式和本地样式表，仅支持简单标签或单类选择器，将加粗、斜体、对齐、有限缩进等映射为枚举。忽略定位、背景、强制字号、字体加载、外链、导入和脚本。处理 `xml:space`、`pre` 和普通 HTML 空白折叠的差别。中文标点避免不当行首与行尾断行，保留 `lang`、`dir` 语义。复杂版式可降级并告知用户。

**加密与版式。** 检查加密清单实际涉及的资源。只涉及未使用的内嵌字体时使用系统字体。受保护的正文、加密 ZIP 条目或依赖脚本才能读取的主内容直接返回明确错误。检查整书和章节级布局设置，混排书若含无法呈现的必读固定页，同样说明限制。

## 7 渲染与阅读位置

### 7.1 连续滚动

1. 打开书籍时只加载书籍摘要、已保存位置及其所在的正文包。首屏就绪后预取前后相邻包，目录分页读取。跨章时只显示自然段落与章节标题，不弹出加载页。
2. 每个包目标为 24～48 KiB 的 UTF-8 序列化数据，硬上限 128 KiB。长段按字素、代码按行、表格按行或单元格拆分，保留样式和延续标识。单个图像只传资源 ID、替代文字和宽高。极端无法拆分的数据返回限制提示。
3. 沿用 `ReaderState.chunks` 的有界窗口。当前实现预取前后正文包，超过 9 包时优先回收距当前包超过 4 包的远端内容。顶部回填、卸载或图片改变高度时，按可见锚点更新前后的 Y 坐标差修正滚动。启用手动补偿时关闭同容器的浏览器自动滚动锚定，防止两次补偿。
4. 图片按已知宽高比占位，自适应正文宽度，点按查看大图，返回后保留原位置。优先加载可见图片，内存紧张时先释放预取图和远端包。保留选区涉及的节点直到复制或取消。读屏模式提供显式「上一段内容 / 下一段内容」，避免焦点节点被回收。
5. 快速跳转时递增视图请求序号，丢弃旧请求的迟到结果。主线程在每帧合并测量与写入。用户连续改字号时，重排变更合并到下一帧，停止调整后再保存偏好。

### 7.2 稳定定位

借鉴 [Readium Locator](https://readium.org/architecture/models/locators/) 中来源、位置与文本上下文的思路。以下是应用内部结构，不要求与 Readium 或 EPUB CFI 互通。

```json
{
  "v": 1,
  "revision": 1,
  "sourceKey": "OPS/Text/c3.xhtml",
  "occurrence": 0,
  "blockNo": 128,
  "offsetUtf16": 8,
  "quote": "窗外的青石路还留着水光。",
  "progress": 0.42
}
```

- `revision` 标明本书的索引代次。`sourceKey + occurrence` 标识来源及其第几次出现，`blockNo` 在当前代次内全书唯一。`offsetUtf16` 是块内规范文本起点到锚点的 UTF-16 代码单元数，存储类型用 `u32`。`quote` 是锚点开始的至多 32 个字素，只在本地用于重建定位。
- 解析端和渲染端共同约定规范文本。行内格式不增加字符，硬换行记 LF，图片记一个 U+FFFC，表格单元以制表符、行以 LF 分隔。省略装饰、自动列表号和重复表头。渲染时为文本节点保存块内起止偏移，虚拟分隔符映射到相邻可见节点。不得用 UTF-8 字节下标直接给 DOM Range 赋值。
- 滚动模式取视口顶部安全线下第一段可见内容，按文本节点的矩形和 [Range](https://developer.mozilla.org/en-US/docs/Web/API/Range/setStart) 查首个可见字素。翻页模式使用当前页的逻辑起点，切换和重排时保留指定的目标锚点。独立图片定位到该块开头。示例 `甲😀乙` 中「乙」的 UTF-16 偏移为 3，Rust 字节偏移为 7，两端必须能往返转换。
- 同代次恢复时按块号查包，把偏移吸附到合法字素边界。重建索引后先在同一来源查找 `quote`，多处命中时选最接近旧进度的一处。找不到则按全书进度近似定位，最后退到章节开头。发生近似恢复时显示「已定位到上次阅读位置附近」。
- 整书进度为 `(当前块之前的主文累计单位 + 当前块内偏移) / 主文总单位`，块权重取 `max(1, 规范文本 UTF-16 长度)`。两种模式共用同一百分比。用户到达主文末尾后显示 100%，此前向下取整并封顶 99%。打开辅助文档沿用主文进度。进度表示所在位置，允许向回阅读。

### 7.3 保存与恢复时机

| 事件 | 行为 |
| --- | --- |
| 停止滚动 520 ms | 沿用当前防抖时间，取最新锚点并写入。持续滚动时每 3 秒至少提交一次 |
| 翻到相邻页 | 新页稳定可见后更新锚点与进度，合并快速连续翻页的保存请求。拖动中、取消翻页或重复触碰已确认的边界不写入 |
| 切换阅读方式 | 冻结原位置，目标布局恢复成功后才保存偏好。单纯切换不得把原位置改写成页首或书末 |
| 目录跳转、链接跳转 | 记录返回点。目标可见后更新主文进度，跳转中间状态不写库 |
| 字号、边距、方向变化 | 保存变更前锚点，重排后复位。布局稳定前暂停滚动引发的保存 |
| 返回书架或切到后台 | 立即提交最近锚点，正常返回先等写入结果。系统强制终止时只能保证恢复到最近一次成功提交 |
| 写入失败或会话过期 | 短暂错误保留最新待写位置并重试。拒绝旧会话、旧代次及乱序请求，避免覆盖新进度 |

每次打开生成新的 `sessionId`，同会话 `sequence` 从 1 递增。原生写队列在执行事务前检查会话、代次和序号，成功后再更新已提交序号。重开书籍先完成前一会话的待写任务。退出时释放请求、Blob URL、图片解码缓存与索引连接。

### 7.4 左右翻页与模式切换

**实现边界**。保持一个 `ReaderView`、一个阅读会话和同一套 `BlockView`。由 Leptos 维护阅读方式和目标位置，`ui/bridge.js` 负责测量实际排版并移动视口。`Chunk` 是传输单位，一包可排成多页，一页也可以跨包。翻页不重新解析书籍，不按固定字数切页，不向数据库写入页码。

#### 7.4.1 如何确定一页

1. **计算可用区域**。滚动模式继续使用 `window` 的纵向滚动。翻页模式将 `#reader-scroll` 固定在可用视口内，扣除安全区、固定上下留白和左右边距，按 `.prose` 的实际宽度排版。导航栏和抽屉覆盖在正文上，显隐不改变页高。离开阅读页时解除文档滚动限制。
2. **按真实行框划页**。`#reader-content` 继续按文档顺序排版。用 `[data-block]`、`[data-offset]` 和 `Range.getClientRects()` 找到页底前最后一条能完整显示的行。只在接近页底的文本块内二分查找断点，按字素边界修正偏移。当前页用半开区间 `[start, end)` 表示，端点使用块号和块内 UTF-16 偏移。显示层将页首移至可视区顶部，并在完整行边界裁切，余下留白，不能露出下一页的半行。
3. **前进与后退**。下一页从本页 `end` 开始。上一页优先取已测得的相邻区间，缓存未命中时以本页 `start` 为排他终点向前装满一屏。在同一布局下，左滑再右滑应回到原区间。只对已确认的翻页做短暂水平过渡，系统要求减少动态效果时直接切页。屏外内容不参与焦点导航。
4. **跨包补齐**。仅预排当前页和相邻页。内容不足一屏时沿 `prev / next` 取包，确认属于当前阅读范围后再拼接。前插或回收正文包会改变 DOM 高度，按逻辑锚点重新测量。尚未取得下一包时保留当前页，加载失败提供重试，不误报书末。维持有界窗口，不启动全书分页。
5. **复杂内容**。TXT 尊重原换行、空行和 `continuation`，同一长段可跨多页。EPUB 图片按比例缩至一页内并可点开大图，图像尺寸确定后复核页界。标题尽量随首行，代码按行、表格按行组分页，保留控件内部横滚。单个不可拆对象高于一屏时，给它独立的可滚动区域和明确的翻页按钮。每次分页必须向前推进，避免空页死循环。

例如某段从 `(128, 0)` 排到 `(128, 164)`，下一页应从 `(128, 164)` 继续。若该页后半段进入下一包的第 129 块，后退时仍回到第 128 块的原位置。页界缓存只在当前会话、索引代次、屏幕有效尺寸和排版参数一致时有效。

#### 7.4.2 切换与重排时保留原句

| 阶段 | 操作 | 需保证的结果 |
| --- | --- | --- |
| 捕获 | 滚动时调用 `captureAnchor`，翻页时读取已稳定显示的页锚点。保存来源、出现次数、块号、偏移及主文进度 | 捕获发生在改变样式、锁定滚动或卸载 DOM 之前 |
| 暂停 | 暂停滚动监听中的保存、预取与回收，取消旧防抖定时器，递增布局请求序号 | 迟到的测量、取包、滚动补偿和设置回执不得覆盖较新的选择 |
| 重排 | 切换样式，让目标正文挂载，等待有效尺寸。翻页时定位包含原句的页，滚动时解除锁定并调用 `scrollToAnchor` | 不重新调用 `open_book`，不丢失目录高亮、「回到刚才」和当前附注上下文 |
| 确认 | 校验目标字符或图片落入正文可视区。保留原锚点，直到用户实际滚动、翻页或跳转 | 反复切换不累积位置偏移。首次打开在恢复完成后才 `confirm_open` |
| 失败 | 取包或测量失败时恢复上一可用布局和原锚点。首次以翻页打开失败可临时用滚动阅读 | 提示「暂时无法分页，已保留阅读位置」，不覆盖偏好。单独的偏好保存失败沿用设置错误提示并允许重试 |

**共用定位入口**。首次打开、目录或脚注跳转、`perform_return`、字号及字体调整、横竖屏变化和迟到的图片尺寸更新都走同一个按模式定位的入口。保留现有「先解除 `loading_initial`、再等正文挂载」顺序，避免对加载占位测量。视觉主题变化若未改变排版尺寸，无需重算页界。

#### 7.4.3 主文、附注与书末

- `reader-formats` 将 EPUB 主文排在辅助文档之前，`IndexReader::get_chunk` 的 `prev / next` 表示物理相邻包。两种模式都要检查 `isMain`。主文的最后一包可由 `isMain && mainStart + mainUnits == totalUnits` 判断，不能只判断 `next == null`。只有实际抵达该包的末行才算到达书末。
- 通过链接进入附注后，在对应 `sourceKey + occurrence` 内翻页或滚动，不顺序跳入另一篇附注。保留 `ReturnPoint` 和主文进度，点「回到刚才」按当前模式恢复主文原句。切换方式本身不新增或消耗返回点。
- `save_position` 在 Rust 端按坐标重新计算进度。确认读到书末时保存最后主文块的合法文字末端，不能只传 `progress = 1`。末块为空时偏移只能为 0，需要内核在确认主文终点后处理空块权重。恢复末端定位时向前补足最后一屏，避免打开空白页。仅因重排让末尾进入视口时保留原进度。
- 当前阅读页的 `current_percent_text` 在进度达到 0.9995 时提前显示 100%，书架的 `percent_text` 则向下取整。两处应共用同一显示规则，进度 0.9995 仍显示 99%，确认终点且进度为 1 时才显示 100%。短文首屏已完整显示时，以用户主动尝试向后翻页或滚到末端作为读完信号。
- 翻页模式停用依赖 `window.scrollY` 的书末判断和滚动保存。离开、切后台及保存重试统一读取最近稳定锚点。串行提交 `save_position`，同一时刻只保留最新待写位置。关闭前取消旧定时器并等在途写入结束，再以 `close_book(finalPosition)` 提交最终位置。

## 8 本地存储

### 8.1 数据归属

```text
<private>/
├── library.db                          # 书架、进度、偏好、附件绑定
├── staging/<job_id>/                   # 未完成的工作，随时可清理
├── books/<book_id>/
│   ├── source                          # 原始字节，只读
│   ├── attachments/<asset_id>          # 用户主动选择的图片
│   └── rev-1/
│       ├── index.db                    # 本代次只读索引
│       ├── cover.webp                  # 可选封面缩略图
│       └── inline/<resource_id>        # 从 Markdown 提取的内嵌位图
└── quarantine/                         # 待核对的孤立目录
<cache>/reader/                         # 可丢弃的缩放图等
```

`<private>` 由宿主返回，`staging` 和 `books` 位于同一私有卷。书籍 ID、任务 ID、附件 ID 使用应用生成的 UUID。包内路径、显示文件名和标题都不能拼接到系统目录。可从原件重建的索引与用户状态分开，系统清空缓存后仍可离线打开书籍。

### 8.2 书架库初始迁移

下列两段 SQL 分别执行在两个独立的空库中。时间字段使用 UTC 毫秒，摘要为 64 位小写十六进制字符串。对每个连接显式启用 [SQLite 外键](https://www.sqlite.org/foreignkeys.html)。书架库启用 [WAL](https://www.sqlite.org/wal.html)，迁移前采用 SQLite 备份接口保留一致快照。

```sql
-- library.db
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
BEGIN IMMEDIATE;
CREATE TABLE books (
    id TEXT PRIMARY KEY NOT NULL,
    format TEXT NOT NULL CHECK (format IN ('md','txt','epub')),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    title TEXT NOT NULL,
    author TEXT,
    encoding TEXT,
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    imported_at INTEGER NOT NULL,
    last_opened_at INTEGER,
    UNIQUE (format, sha256)
);
CREATE INDEX books_recent ON books(last_opened_at DESC, imported_at DESC, id);

CREATE TABLE positions (
    book_id TEXT PRIMARY KEY NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    locator_json TEXT NOT NULL,
    chapter_title TEXT,
    updated_at INTEGER NOT NULL
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value_json TEXT NOT NULL
);
CREATE TABLE attachments (
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    ref_key TEXT NOT NULL,
    asset_id TEXT NOT NULL UNIQUE,
    mime TEXT NOT NULL,
    PRIMARY KEY (book_id, ref_key)
);
CREATE TABLE pending_deletes (
    book_id TEXT PRIMARY KEY NOT NULL,
    queued_at INTEGER NOT NULL
);
PRAGMA user_version = 1;
COMMIT;
```

书架查询按 `last_opened_at DESC, imported_at DESC, id ASC`，从未打开的书排在最近阅读列表之后。最后打开时间只在首屏成功呈现后更新。搜索使用 Rust 做 Unicode 大小写处理，按书名子串过滤。偏好用 `reader.v1` 键和有类型的 JSON，缺省字段回退至第 3 节默认值。

### 8.3 单书索引初始迁移

```sql
-- index.db
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = DELETE;
BEGIN;
CREATE TABLE sources (
    source_id INTEGER PRIMARY KEY,
    source_key TEXT NOT NULL,
    occurrence INTEGER NOT NULL CHECK (occurrence >= 0),
    is_main INTEGER NOT NULL CHECK (is_main IN (0,1)),
    UNIQUE (source_key, occurrence)
);
CREATE TABLE chunks (
    chunk_no INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES sources(source_id),
    first_block INTEGER NOT NULL UNIQUE,
    last_block INTEGER NOT NULL CHECK (last_block >= first_block),
    main_start INTEGER NOT NULL CHECK (main_start >= 0),
    main_units INTEGER NOT NULL CHECK (main_units >= 0),
    blocks_json TEXT NOT NULL
);
CREATE INDEX chunks_by_progress ON chunks(main_start) WHERE main_units > 0;
CREATE TABLE targets (
    source_id INTEGER NOT NULL REFERENCES sources(source_id),
    fragment TEXT NOT NULL,
    block_no INTEGER NOT NULL,
    offset_utf16 INTEGER NOT NULL CHECK (offset_utf16 >= 0),
    PRIMARY KEY (source_id, fragment)
);
CREATE TABLE toc (
    ordinal INTEGER PRIMARY KEY,
    depth INTEGER NOT NULL CHECK (depth >= 0),
    title TEXT NOT NULL,
    source_id INTEGER NOT NULL,
    fragment TEXT NOT NULL,
    FOREIGN KEY (source_id, fragment) REFERENCES targets(source_id, fragment)
);
CREATE TABLE resources (
    resource_id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('epub','inline','attachment')),
    ref_key TEXT NOT NULL,
    mime TEXT,
    width INTEGER,
    height INTEGER,
    UNIQUE (kind, ref_key)
);
PRAGMA user_version = 1;
COMMIT;
```

- `targets.fragment` 为空串表示该来源的开头。内核验证目标块存在、属于给定来源且偏移合法。包内块号无重叠且连续。定位时按 `first_block <= ? ORDER BY first_block DESC LIMIT 1` 查包，再检查 `last_block`。
- `main_start` 为本包之前的主文累计单位，辅助包的 `main_units` 为 0。总量为所有包的 `main_units` 之和。实际块长和块内偏移来自 `blocks_json`。资源表仅登记经校验的内部引用，MD 手动绑定在书架库查找。
- **升级与回滚**。每次结构升级按 `user_version` 逐版事务迁移。索引格式变化或更改编码时先新建 `rev-N`，验证结束后，在书架库同一事务更新代次、编码、可能变化的书名及迁移后的进度。旧索引在新版本首屏验证成功且旧连接释放后清理。失败时恢复旧代次和原定位。遇到未知的更高版本禁止直接覆写。
- **用户数据优先**。书架库迁移失败停止写入并恢复快照，不能静默清库。索引损坏可重建。手动附件替换采用新 ID 写完后再切换映射，最后回收旧文件。

### 8.4 阅读方式偏好

沿用 `library.db` 的 `settings` 表和 `reader.v1` 键。拟在 `ReaderPreferences` 增加 `reading_mode: ReadingMode`，Rust 枚举 `Scroll / Paged` 对应 JSON 小写值 `scroll / paged`。保留结构体的 Serde 默认值策略，默认 `Scroll`。示例为已选择翻页的完整偏好。

```json
{
  "theme": "system",
  "fontSize": 19,
  "lineHeight": 1.75,
  "margin": 24,
  "font": "system",
  "readingMode": "paged"
}
```

| 场景 | 生效方式与写入规则 |
| --- | --- |
| 首次安装、旧版 JSON 缺少 `readingMode` | 采用 `scroll`，保留原主题、字号、行距、边距及字体 |
| 打开 EPUB 或 TXT | 以 `OpenBookResponse.format` 判定资格，读取全局偏好。任一格式切换成功后，另一种格式下次打开也使用新方式 |
| 打开 Markdown | 隐藏方式选择器，实际使用 `scroll`。只覆盖当前视图，不把 `scroll` 写回全局。调整其他选项或恢复 Markdown 排版默认值时也保留原 `readingMode` |
| EPUB 或 TXT 点击「恢复默认」 | 恢复 `ReaderPreferences::default()`，包含连续滚动，按原锚点恢复 |
| 持久化值未知或无效 | 读库时先单独修正该字段为 `scroll`，避免整份 JSON 反序列化失败导致字号、主题一起丢失。接口拒绝非法写入 |

沿用 `get_settings` 与 `save_settings`，无需新增 Tauri 命令、权限、数据表或索引版本。全局设置写入串行化，合并连续修改，旧回执不能覆盖较新的字号或模式。书籍位置仍用 `Locator v1` 独立保存，模式、屏幕坐标、页界缓存和页码均不写入定位数据。

## 9 应用接口

### 9.1 命令契约

以下为待实现的本地命令。Rust 函数名使用 `snake_case`，请求字段和返回对象通过 Serde 映射为 `camelCase`。ID 均为不透明字符串。应用不开放 HTTP 接口。结构化数据走 Tauri IPC，图片使用 [二进制响应](https://v2.tauri.app/develop/calling-rust/)，不通过 JSON 传整书或 Base64 大图。

| 命令 | 主要输入 | 成功结果和约束 |
| --- | --- | --- |
| `start_import` | 无 | 立即返回 `jobId`，后台启动系统选择器。已有任务时返回 `BUSY` |
| `get_import` / `cancel_import` | `jobId` | 读取最近快照或请求取消，重复取消幂等。提交后返回实际终态 |
| `preview_text` / `confirm_text` | `jobId, format, encoding` | 返回有限长度预览或继续索引。只在需要确认时接受 |
| `redecode_book` | `bookId` | 启动重新解码任务，复用预览和确认流程，仅 MD、TXT 可用 |
| `list_books` | `query, cursor, limit` | 返回摘要数组和下一游标，每页默认 30，最多 100。修改排序或搜索条件需刷新 |
| `get_cover` | `bookId` | 返回封面缩略图二进制，缺失时 UI 生成文字书封 |
| `open_book` | `bookId` | 返回 `sessionId, format, revision, locator, firstChunk, totalUnits, warnings` 等，按 `format` 选择适用的阅读方式，无进度从首个主文块开始 |
| `confirm_open` | `sessionId` | 首屏挂载成功后登记打开时间，重复调用不重复更新 |
| `get_toc` | `sessionId, cursor, limit` | 按顺序返回目录项和内部目标标识，最多 100 条 |
| `resolve_target` | `sessionId, targetId` | 返回目标位置、所在包号和主文或辅助标记 |
| `get_chunk` | `sessionId, chunkNo` | 返回限定大小的正文包及相邻可读包号。越界返回错误 |
| `get_image` | `sessionId, resourceId, sizeClass` | 仅允许本会话书籍资源和预定义尺寸，返回重编码位图 |
| `bind_image` | `sessionId, resourceId` | 仅限 Markdown 的本地图片占位，调起系统图片选择并更新映射 |
| `save_position` | `sessionId, sequence, locator` | 校验代次与坐标后事务保存，返回已接受序号 |
| `close_book` | `sessionId, finalPosition?` | 处理最终位置后释放会话。失败时保留重试机会 |
| `get_settings` / `save_settings` | 无 / `preferences` | 返回规范化偏好，新增 `readingMode` 取 `scroll` 或 `paged`，兼容规则见第 8.4 节 |
| `relink_book` | `bookId` | 对副本丢失的书重新选择原件，校验格式和摘要，原位重建 |
| `remove_book` | `bookId` | 经界面确认，移除当前书和关联数据。再次移除同一 ID 返回成功 |

`import-progress` 事件只用作通知。前端先订阅，再发起任务，恢复前台或丢失事件时通过 `get_import` 读取最新快照。内核为每个任务递增 `eventNo`，界面忽略过期事件。下例为已知总量时的进度，未知时 `total` 为 `null`。

```json
{
  "jobId": "537ac7b7-7236-45dc-98ef-8c806f3b6a8d",
  "eventNo": 6,
  "phase": "copying",
  "completed": 1048576,
  "total": 4194304,
  "unit": "bytes"
}
```

终态 `ready` 和 `existing` 携带 `bookId`，`cancelled` 静默返回，`failed` 携带可本地化错误。`preview` 携带可选格式和编码。任务状态以进程内快照为准，进程终止后按第 5 节执行恢复。

### 9.2 视图收到的正文包示例

```json
{
  "chunkNo": 9,
  "sourceKey": "OPS/Text/c3.xhtml",
  "occurrence": 0,
  "isMain": true,
  "prev": 8,
  "next": 10,
  "blocks": [
    {"no": 127, "kind": "heading", "level": 2, "text": "第三章 雨后的石桥"},
    {"no": 128, "kind": "paragraph", "inlines": [
      {"kind": "text", "text": "清晨的雨停下了。窗外的青石路还留着水光。"}
    ]},
    {"no": 129, "kind": "image", "resourceId": "r17", "alt": "雨后的石桥", "width": 1200, "height": 800}
  ]
}
```

视图按 `kind` 穷举渲染，未知类型以可读提示和兼容文本回退。禁止把数据作为 HTML 字符串、事件处理器、CSS 表达式或任意 URL 使用。首屏和后续翻阅使用相同的包结构。

## 10 安全与异常处理

### 10.1 本地文件的信任边界

所有文件内容均视作外部输入，包括书名、作者、目录、代码示例、图片和文件名。约束参考 [OWASP 文件处理建议](https://cheatsheetseries.owasp.org/cheatsheets/File_Upload_Cheat_Sheet.html)、[XML 外部实体防护](https://cheatsheetseries.owasp.org/cheatsheets/XML_External_Entity_Prevention_Cheat_Sheet.html) 和 [文本安全渲染建议](https://cheatsheetseries.owasp.org/cheatsheets/Cross_Site_Scripting_Prevention_Cheat_Sheet.html)。

| 风险 | 设计措施 |
| --- | --- |
| 容器路径与解压开销 | 先限中央目录大小和条目数，再建条目索引。拒绝绝对路径、盘符、反斜杠、空字节、符号链接、重复规范名和越界路径。对条目名和文内相对 URL 分别做规范化。仅按需读取，不整包释放到文件系统 |
| XML 与样式解析 | 不加载外部 DTD，不解析外部实体，拒绝自定义实体声明。兼容常见无内部子集的文档类型声明。限制节点深度、属性长度、样式规则和嵌套层数，禁止从样式读取任意 URL |
| 主动内容 | 剥离脚本、事件属性、嵌入框架、表单、对象、远程引用和任意 SVG 代码。仅由本地组件构造 DOM。所有文字走文本节点，位图仅使用验证后的本地 Blob，离开时回收 |
| 应用权限 | 按 [Tauri Capabilities](https://v2.tauri.app/security/capabilities/) 在构建时显式登记 `AppManifest::commands`，只授权本地主窗口所需命令。每次调用还需校验 ID、会话和资源归属。禁用远程页面调用、任意文件读写、Shell 和外部导航 |
| WebView 策略 | 按 [Tauri CSP](https://v2.tauri.app/security/csp/) 限制脚本和样式为本地构建产物，WASM 仅放行所需的 `'wasm-unsafe-eval'`。连接限平台所需 IPC，图片限本地与 `blob:`，禁用对象与框架。发布包移除开发服务器例外并做离线回归 |
| 隐私与备份 | 默认无遥测、无书籍上传。日志只保留错误码、阶段、耗时与大小档位，禁写正文、文件名、完整路径、摘要和定位摘录。书库放入 [Android 不备份目录](https://developer.android.com/identity/data/autobackup)，iOS 对书库设置并验证[备份排除标记](https://developer.apple.com/documentation/foundation/urlresourcekey/isexcludedfrombackupkey)。向用户说明卸载或清除数据可能丢失本机记录，建议保留原件 |

### 10.2 资源预算

下表为首轮测试的保护阈值，按真机结果调整。MiB 按 1,048,576 字节计算。对声明值和实际读取量分别校验，达到上限立即中止超限操作。全书无法安全读取时拒绝导入，只有非关键媒体超限时局部降级。

| 资源 | 首版建议上限 | 处理依据 |
| --- | --- | --- |
| 原文件 | TXT 100 MiB，MD 8 MiB，EPUB 200 MiB | 选择类型未知时先按全局 200 MiB 封顶，完成判型后再按格式限制 |
| 文本 | MD 解码后 16 MiB，TXT 以流式处理 | MD 整篇解析，限制语法栈深度 128。TXT 不将整书一次放入内存 |
| EPUB 容器 | 10,000 条目，中央目录 8 MiB，声明及顺次展开总量 512 MiB | 单个 XHTML、XML 或 CSS 资源 8 MiB，XML 层级 128。实际读取时独立计数，超限即停 |
| 图片 | 单图压缩后 16 MiB，解码前检查不超过 1,600 万像素且单边 ≤ 8,192 | 首版支持 JPEG、PNG、静态 WebP。串行解码，限制中间分配，阅读图长边 ≤ 2,048，缩略图长边 ≤ 320 |
| 索引与缓存 | 每本派生文件 512 MiB，磁盘缩放图缓存 128 MiB，已解码图片缓存目标 24 MiB | 按近期使用顺序淘汰。逐批检查空间，优先清可再生缓存，不清用户书籍和附件 |

### 10.3 错误和操作

统一错误对象为 `{code, phase, retryable, action}`，必要时附不含敏感路径的章节序号，底层堆栈不直达界面。

| 错误码 | 用户所见 | 操作 |
| --- | --- | --- |
| `UNSUPPORTED_FORMAT` / `EMPTY_CONTENT` | 请选择有内容的 MD、TXT 或 EPUB 文件 | 重新选择 |
| `SOURCE_UNAVAILABLE` | 暂时读不到文件，请检查授权或先下载到手机 | 重试或重选 |
| `ENCODING_REQUIRED` | 无法确定文字编码 | 进入预览，用户决定 |
| `BROKEN_EPUB` | 书籍结构不完整，无法读取指定章节 | 查看原因，换一份文件 |
| `PROTECTED_CONTENT` / `UNSUPPORTED_LAYOUT` | 此书受保护或使用暂不支持的版式 | 分别解释限制，返回书架 |
| `LIMIT_EXCEEDED` / `NO_SPACE` | 超出可处理范围，或手机空间不足 | 显示具体限制或清缓存后重试 |
| `INDEX_CORRUPT` / `SOURCE_MISSING` | 需要修复本地副本 | 优先自动重建，缺原件再重新关联 |
| `STALE_SESSION` / `INVALID_TARGET` | 当前位置已变化或目标不存在 | 刷新会话或回到原处，保留已保存的进度 |
| `SAVE_FAILED` | 最新进度未保存 | 重试或明确选择放弃本次更新 |
| `BUSY` / `CANCELLED` | 正在导入另一本书，或已取消 | 显示当前任务或安静返回书架 |

## 11 测试与验收

### 11.1 必测样本

每个样本保留输入、预期章节顺序、正文首尾片段、图片数量、目标位置和预期错误码。对小样本比较全部规范文本，对大样本逐段比对并检查末尾。使用自行编写或取得使用权的文件，合规 EPUB 可参考 [W3C EPUBCheck](https://github.com/w3c/epubcheck) 校验样本结构。损坏样本单独标记预期失败。

| 编号 | 输入和操作 | 通过标准 |
| --- | --- | --- |
| MD-01 | 第 6 节样本，增加重复标题、跨段引用、脚注、长表格和未闭合代码围栏 | 标题跳转正确，代码逐字保留，长表仅内部横滚，未闭合语法按解析规则展示 |
| MD-02 | 相对图片、同图两次引用、内嵌 PNG、失效远程图和原始 HTML | 补图一次即可显示两处，重启后仍在。离线占位，HTML 中的事件不执行 |
| TXT-01 | 同一中文段落分别保存为 UTF-8、带 BOM 的 UTF-16LE/BE、GBK、GB18030 和 Big5 | 选对编码后与对应原文逐字相同。短文本可手动纠正，切换失败保留旧版本 |
| TXT-02 | 混合换行、连续空行、全角空格、最后一行无换行，中文与 emoji 跨 64 KiB 边界 | 无丢字、重复字和意外替换符，空行及原始缩进保留 |
| TXT-03 | 50 MiB 小说、无标题文章、数十万字单行、正文含「第三章」 | 按需加载可读至末尾，伪标题不误分章，无标题文件可定位 |
| EP-01 | EPUB 2，NCX 顺序与文件名不同，章节放在子目录 | 正文顺序与 spine 一致，目录层级和锚点正确，封面可见 |
| EP-02 | EPUB 3，嵌套 nav、中文编码路径、相对图片、跨章脚注、非线性附注 | 图片可见，跳转命中段落，附注返回原句，主进度未被附注覆盖 |
| EP-03 | 无封面、缺目录、损坏单图、末章缺失、固定版式、受保护正文，分别导入 | 前三项有可读降级，后三项说明具体失败原因，无空白成功记录 |
| IMP-01 | 同名不同内容、不同名相同内容、同一文本分别以 MD 与 TXT 导入 | 分别得到两本、一本、两本。重复导入保留先前位置 |
| IMP-02 | 选择器取消、未知大小、空间不足、复制中断、重命名后事务提交前强制结束 | 重启无半本书或重复书，原文件完好。可以正常重试 |
| POS-01 | 含 `甲😀乙`、组合音标、行内代码、图注的段落，改字号、旋转、切后台、重启 | 正常保存后同一句可见，无代理对截断。异常终止恢复到最后成功写入点 |
| POS-02 | 先跳第十章再跳第二章，模拟请求乱序和旧会话迟到写入 | 读者看到第二章，重开仍为第二章。回读时进度可减小 |
| DB-01 | 破坏单书索引、重建中断、低版本迁移、删除后注入清理失败 | 可从原件重建，失败回滚，附件映射保留。重启后继续清理且不影响其他书 |
| SEC-01 | 含越界路径、超限压缩数据、实体声明、脚本和远程资源的受控测试样本 | 按规则拒绝或局部降级，无越界写入、非预期联网、命令调用或崩溃 |
| UI-01 | 320、390、430 逻辑像素宽度，横屏、200% 字体、三主题、读屏与减少动态效果 | 入口可触达，无内容遮挡或整页横滚，焦点顺序正确，面板可退出 |

### 11.2 性能目标和测量

建议以 4 GB 内存、60 Hz、Android 10 或更高版本的 ARM64 真机作为初始基线，再加一台较新系统手机做对照。使用 release 包，记录型号、系统、WebView 版本、可用空间、样本摘要和缓存状态。时间类指标每种场景独立跑 20 次，升序后取第 19 个值作为 P95。下述数字均待实测。

| 指标 | 起止点及样本 | 建议 P95 目标 |
| --- | --- | ---: |
| 冷启动 | 进程未运行，100 本书，从启动到书架可点 | ≤ 2 s |
| 再次打开 | 索引已存在，从点书到目标段可滚动或翻页，不等非关键配图 | ≤ 800 ms |
| TXT 首次导入 | 本机 10 MiB 中文文本，系统返回文件至首段可读 | ≤ 5 s |
| MD 首次导入 | 本机 1 MiB，含代码和 20 个表格，同上 | ≤ 3 s |
| EPUB 首次导入 | 本机 20 MiB，100 章，正文解压后约 5 MiB，同上 | ≤ 8 s |
| 已索引目录跳转 | 从点击到目标文字可见 | ≤ 350 ms |

另做 30 分钟滚动与跳章压力测试。60 Hz 设备记录帧耗时分布，目标 P95 ≤ 25 ms。采集宿主与 WebView 相关进程的内存，分别记录空书架、长文、图片密集页和退出后的数值。初始目标为相对空书架的峰值 PSS 增量 ≤ 180 MiB，连续开关同一本书 20 次后无持续增长。若超标，按解析、索引、IPC、DOM 布局和图片解码分别定位。

### 11.3 验收记录

文档设计阶段可直接验证 SQL 初始迁移、示例 JSON 和配色。按第 3 节色值计算，日间、纸色、夜间的最小文字对比度分别约为 5.44∶1、5.02∶1 和 7.91∶1。真机验收仍需核对禁用态、透明叠层、选择态等最终渲染效果。

每次候选发布记录构建版本、设备、样本、用例编号、期望与实际结果、复现步骤及修复版本。上表用例全部通过、首版性能目标完成复核、无未解决的数据丢失或必读内容缺失问题，才可标记 Android 首版完成。iOS 使用同一套样本独立验收。

### 11.4 翻页与滚动专项验收

以下是 1.1 待执行的新增用例。原有浏览器回归报告只代表当时的滚动版。位置检查须同时核对实际可见的文字与 `blockNo / offsetUtf16`，仅检查百分比会漏掉首屏恢复到顶部的问题。

| 编号 | 操作与样本 | 通过标准 |
| --- | --- | --- |
| MODE-01 | 用缺少模式字段、字号为 23 的旧偏好启动。TXT 切到翻页，重启后打开 EPUB | 首次滚动且字号仍为 23，重启后 EPUB 使用翻页。恢复默认后两种格式回到滚动 |
| MODE-02 | 翻页偏好下打开 MD，修改字体并恢复默认，横滚宽表与代码块，再打开 TXT | MD 无模式按钮，无翻页动作，TXT 仍用翻页 |
| MODE-03 | 在 TXT 长段中间和 EPUB 带行内链接的段落分别连续切换 10 次，期间不移动正文 | 原句每次都可见，保存位置不逐次偏移，目录高亮和进度不跳到开头或末尾 |
| MODE-04 | 长 TXT 含 emoji、空行、超过 4,096 字素的单行，连续翻过超过 9 个正文包，再反向翻回 | 左滑前进、右滑后退。连续页的末端和下一页起点相等，无半行、漏字、重字、空白死页或越读越大的窗口 |
| MODE-05 | EPUB 2/3 跨章翻页、点目录、打开附注，在附注切换模式后「回到刚才」 | 按阅读顺序跨章，跳转目标可见，附注不改主文进度，返回原句。末页不会顺序进入附注 |
| MODE-06 | 在第一页、最后一页、仅有一页的短文及末尾含空行的书上反复滑动，退出再重开 | 首尾不越界、不循环，进度 0.9995 在阅读页和书架均显示 99%。读完后两处均显示 100%，重开显示最后一屏，向前回读进度可降低 |
| MODE-07 | 翻页后调至最大字号、改边距、旋转屏幕，模拟延迟加载大图 | 原句或目标图片仍在视口，图片可放大，超高对象可读到底，页界重新计算 |
| MODE-08 | 轻触、短拖、斜滑、长按复制、操作链接与表格、边缘返回、读屏按钮翻页 | 每次只执行预期操作，工具栏不误弹，Android 返回优先关闭弹层，读屏可独立翻页 |
| MODE-09 | 快速翻页和切换，模拟慢取包、旧回执、偏好保存失败、切后台、关闭再打开 | 无迟到跳页。正文加载失败保留原页并可重试，保存失败有提示，重开恢复最后成功保存的位置 |

**验证分层**。在 `crates/reader-core/tests/flows.rs` 扩展偏好往返、进度与附注测试。在 `tools/mock/mock-tauri.js` 构造旧偏好、跨包长段与延迟响应，用 `tools/e2e_ui.mjs` 检查真实 DOM 页界和重开位置。最后在 Android WebView 真机上检查边缘手势、选字、旋转、长文内存和图片重排。沿用第 11.2 节的基线，分别记录缓存命中翻页、跨包翻页及模式切换耗时。

## 12 工程实施与发布

### 12.1 环境和建项

Windows 建议准备 Rust stable MSVC 工具链、Visual Studio C++ 构建工具、WebView2、Android Studio、匹配的 JDK、Android SDK、NDK、构建工具与调试设备。设置 `JAVA_HOME`、`ANDROID_HOME`、`NDK_HOME`。iOS 另需 macOS、完整 Xcode、目标工具链与签名配置。以 [Tauri 环境要求](https://v2.tauri.app/start/prerequisites/)、[项目模板](https://v2.tauri.app/start/create-project/) 和 [CLI 参考](https://v2.tauri.app/reference/cli/) 为准。

以下建项命令仅供从零搭建时参考。现有拾页项目已包含 Android 工程和自定义原生桥，按 [README 构建环境](./README.md#构建环境) 进行增量开发，避免重新初始化覆盖原生修改。

```powershell
rustup target add wasm32-unknown-unknown
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install create-tauri-app --locked
cargo install tauri-cli --version "^2" --locked
cargo install trunk --locked
cargo create-tauri-app
```

假定模板项目名为 `reader`，在项目根目录执行以下命令。每个平台的 `init` 仅首次执行，`dev` 和 `build` 按需分别执行。

```powershell
Set-Location -LiteralPath .\reader
cargo tauri android init
cargo tauri android dev
cargo tauri android build
```

在 macOS 上配置好对应 Rust 目标并打开同一工程后使用以下命令。

```sh
cargo tauri ios init
cargo tauri ios dev
cargo tauri ios build
```

将前端移至 `ui/` 时同步调整 Tauri 的 `beforeDevCommand`、`beforeBuildCommand` 工作目录及 `frontendDist` 路径。确认移动设备可访问开发服务器，发布包只读取打包资源。版本锁定后，CI 按相同版本安装 Trunk、Tauri CLI、SDK 和 NDK。

### 12.2 交付顺序

| 阶段 | 实施任务 | 退出条件 |
| --- | --- | --- |
| M0 技术验证 | 在 Android 真机跑通 Leptos、文件选择、Rust 读流、IPC 文本和图片、系统返回 | 选取本地 TXT 能显示中文、选字复制。长段、图片和切后台可复现测试，确认 WebView 兼容性 |
| M1 书架与 TXT | 建立共享模型、任务状态、私有副本、数据库、编码预览、基础阅读和续读 | 可导入、重开、去重、移除。通过 TXT、导入和数据库关键用例 |
| M2 Markdown | 事件转换、标题导航、代码、表格、脚注与图片补齐 | MD-01 / MD-02 通过，与 TXT 共用阅读组件 |
| M3 EPUB | 容器检查、OPF、spine、nav、NCX、XHTML、媒体、锚点与附注 | 两代 EPUB 样本均可从头读到尾，损坏和超范围文件可解释 |
| M4 体验与稳定性 | 三主题、面板、长文窗口化、位置迁移、无障碍、异常恢复和性能优化 | 第 11 节全套 Android 验收记录齐全，产出可安装测试包 |
| M5 iOS 适配 | 补充 Swift 文件访问、系统目录、安全区、生命周期、签名和真机回归 | 同一批书的正文、目录与定位语义一致，独立记录 iOS 版本和测试结果 |

**优先验证的风险**。M0 用长篇中文 TXT 验证端到端导入，再用预制正文包模拟宽表和多章图文，提前检查布局。M2 和 M3 分别用真实 Markdown 和 EPUB 做完整回归。若 WASM 无法稳定启动，先检查构建产物和 CSP，再评估 WebView 基线。若图片拖慢阅读，优先做解码限流和缩放。若导入时间主要花在索引写入，先验证批量事务与包大小。每次只调整一类参数，保留同样本前后数据。

### 12.3 自动化和发布清单

- **每次合并**。执行 `cargo fmt --all -- --check`，对原生各 crate 做 Clippy 与 `cargo test`，对 `ui` 单独做 `wasm32-unknown-unknown` 目标检查与 Trunk 发布构建。加入解析样本快照、位置往返、迁移回滚和取消任务测试。检查新增依赖的许可证与安全公告。
- **候选包**。清洁环境重新构建，验证全新安装、旧库升级、离线重启、无外部请求和拒绝文件授权后的恢复。保留测试日志、性能报告、已知限制和本版本数据库迁移说明。签名密钥只在受控环境中使用。
- **Android**。内测提供可直接安装的签名 APK，商店渠道准备 AAB。确认应用 ID、版本号、权限和备份规则，检查 release 包未启用远程调试。参见 [Android 签名](https://v2.tauri.app/distribute/sign/android/) 与 [Google Play 分发](https://v2.tauri.app/distribute/google-play/)。
- **iOS**。核对 Bundle ID、签名、文档选择器和隐私声明，先完成真机与 TestFlight 验证，再决定公开发布。参见 [App Store 分发](https://v2.tauri.app/distribute/app-store/)。
- **回退**。保留上一稳定构建及与之匹配的迁移前备份。遇到导致书籍损坏、无法打开或误删副本的问题时暂停发布，优先交付兼容当前数据库的修复版本。回退前检查数据版本，避免旧程序覆盖新数据。

**首个可演示版本的完成标志**是用户能从手机导入一本 GB18030 中文 TXT，通过目录读到中间，调大字号、退出应用、移走外部原件，再打开时回到原句。接入 Markdown 和 EPUB 后，三种文件都必须通过这一流程。

### 12.4 阅读方式增量开发顺序

| 顺序 | 现有文件 | 本次设计对应的改动 |
| --- | --- | --- |
| 1 | [共享模型](./crates/reader-model/src/api.rs) · [阅读服务](./crates/reader-core/src/reading.rs) | 扩展 `ReaderPreferences` 的默认值和读取兼容逻辑，核对末块为空时的进度计算 |
| 2 | [阅读视图](./ui/src/reader.rs) · [全局状态](./ui/src/state.rs) | 由 `ReaderView` 向 `LayoutPanel` 传递格式，在 `change_preferences` 区分持久偏好和当前生效方式，将固定的滚动复位改为按模式复位 |
| 3 | [浏览器桥](./ui/bridge.js) · [Rust 桥](./ui/src/bridge.rs) · [正文组件](./ui/src/components.rs) · [样式](./ui/styles.css) | 保留滚动锚点能力，补充行框测量、可见页定位、手势仲裁和超高块处理。沿用同一套正文与选字能力 |
| 4 | [阅读视图](./ui/src/reader.rs) · [索引读取](./crates/reader-store/src/index.rs) | 复用现有包元数据，区分主文与附注。统一打开、跳转、返回、预取、换页和保存路径。核对阅读页与书架百分比显示一致 |
| 5 | [核心回归](./crates/reader-core/tests/flows.rs) · [模拟后端](./tools/mock/mock-tauri.js) · [界面回归](./tools/e2e_ui.mjs) | 跑原有用例与第 11.4 节新增用例，记录浏览器和真机结果。本文档修订本身不代表功能已交付 |
