# 拾页 · 手机阅读器（Android 首版）

按照 [Rust手机阅读器技术设计.md](./Rust手机阅读器技术设计.md) 实现的离线手机阅读器：
Rust 负责解析、存储和阅读核心，Tauri 2 负责 Android 宿主与系统能力，
Leptos 0.8（WASM）负责界面。书库、索引、图片和阅读进度都留在设备私有目录，
应用不申请网络权限。

已按技术文档 **1.1（2026-12-24）** 新增 EPUB/TXT 的「左右翻页」阅读方式：
在排版面板中与「连续滚动」切换，两种格式共用全局偏好，Markdown 始终滚动；
切换、翻页、跳转与重排都会保留原来的可见句／页锚点。

当前交付是 **Android release 优化 APK（用本机 Android 调试 keystore 签名，供侧载验收）
以及一个 debug APK**，并附带可重复运行的 Rust 测试、
无头浏览器 UI 回归测试和手机尺寸截图。

## 已实现功能

### 书架

- 首次启动的空书架、本地插图、导入入口。
- 按书名搜索（忽略大小写，UTF-16 安全的 Rust 小写匹配）与无结果状态。
- 最近阅读优先排序；连续滚动分页（尚未读过的书不显示进度条）。
- 书籍信息面板：格式、大小、导入日期、编码、阅读进度。
- 移除确认弹窗：默认焦点在「取消」；只删除应用私有副本、索引、图片和进度，
  不修改或删除用户原文件。

### 导入与编码

- 通过 Android 系统文件选择器（SAF，`ACTION_OPEN_DOCUMENT`）单选文件，
  不申请存储权限。Kotlin 插件把内容按块复制到 Rust 预分配的应用私有暂存目录，
  支持取消，超限/过慢时有界读取。
- 支持 `.md`、`.markdown`、`.txt`、`.epub`（扩展名大小写不敏感）。
  无扩展名时嗅探 EPUB 或让用户在 TXT/MD 间确认；其它格式明确拒绝。
- 限制：MD ≤ 8 MiB、TXT ≤ 100 MiB、EPUB ≤ 200 MiB；图片 ≤ 16 MiB、
  单边 ≤ 8192、总像素 ≤ 1600 万。
- SHA-256 内容去重：同格式同内容提示已存在，可留在书架或继续阅读已存在书籍。
- 非 UTF-8 文本（以及带 BOM 的 UTF-16）先进入编码确认：
  UTF-8、GB18030、GBK、Big5、UTF-16LE/BE 候选即时切换预览（开头与中段），
  确认后才完整解码。完整解码出现替换字符视为失败而不是静默导入。
- 导入中断/取消进入可解释的终态；暂存目录启动清理，崩溃遗留不进入书架。
- MD / EPUB 的「更改编码」重新解码：先写新 revision，提交阶段不可取消；
  成功后原子切换并删除旧 revision，失败保留旧 book 与旧索引。

### 支持的内容

- **TXT**：按编码解码与规范化换行，识别常见中文章节标题；
  无章节时全文一个条目或约每两万字符一个位置条目；超长行按 4096 字符分片。
- **Markdown**：CommonMark + 表格、删除线、任务列表、脚注；
  标题锚点、代码块、引用、列表、表格、图片、主题分隔线。
  原始 HTML 只作为文本显示，绝不执行。远程图片只显示占位（不加载网络资源）。
  data URI 图片校验后显示；Markdown 的本地图片作为可绑定占位，
  用户可通过系统图片选择器把一张已校验的图片绑定到该位置（原文件不改写）。
  外部链接不自动打开，点按只会复制链接文本。
- **EPUB**：手写安全 ZIP 读取；EPUB2 NCX 与 EPUB3 nav 目录、spine 顺序、
  辅助文档（linear=no）不参与主文进度、书内链接与脚注/尾注目标解析、
  manifest 图片资源、显式封面。脚本、内嵌事件属性与隐藏内容不进入正文。
  固定版式（pre-paginated）与加密/DRM 内容明确拒绝；EPUB 自带 CSS 不执行。
- **通用安全限制**：ZIP 路径穿越、重复路径、符号链接、条目数/解压总量、
  中央目录大小、XML 深度/节点/属性数、DTD 实体、PNG/JPEG/WebP 解码校验。

### 阅读

- 连续滚动阅读，正文按块索引、按约 32 KiB（硬上限 128 KiB）分块加载；
  预取前后相邻块，内存窗口只保留当前块附近（典型不超过 9 个）。
- 稳定锚点：块号、UTF-16 偏移和短引文；滚动时显示单一百分比与当前章节。
- 离开、切后台时保存位置；滚动中 520 ms 防抖并节流直存；旧序号保存不会覆盖新位置。
  重新打开按 revision → 引文 → 进度迁移；索引损坏时从私有原文件重建并返回提示。
- 位置保存失败保留在屏幕并提供重试；不会静默吞掉错误。
- 目录（懒加载、当前章节高亮、半屏/全屏）；书内链接、脚注引用跳转；
  跳到其它章节时出现「回到刚才」可返回原句。
- 大图查看器（含图注），远程图片与缺失图片为不联网的占位。
- 更改编码入口在「更多」面板内，用于乱码重解码。

### 阅读方式：连续滚动 / 左右翻页（技术文档 1.1 新增）

- 打开 EPUB 或 TXT 的「排版」面板，在真实正文预览和主题之间新增
  **「阅读方式」** 二选一：**连续滚动**（默认）与 **左右翻页**。
  切换后排版面板保持打开，选中状态即时更新。「恢复默认」对这几种格式同时
  恢复为连续滚动；Markdown 不显示该选择器，始终滚动，其排版「恢复默认」
  也会保留全局的 `readingMode`，不会把它写回 `scroll`。
- 偏好：`ReaderPreferences` 增加 `readingMode: "scroll" | "paged"`（默认
  `scroll`），继续复用 `settings.reader.v1`，没有新增表、索引版本或 Tauri 命令。
  旧版缺少该字段的 JSON 按 `scroll` 读取；只有该字段损坏时单独修正为
  `scroll`，主题、字号、行距、边距、字体等保持不变。前端设置写入现在串行合并，
  连续点击时旧回执不会覆盖新的字号或阅读方式。
- 翻页布局：同一个 `ReaderView`、同一个阅读会话、同一套 `BlockView`。
  `ui/bridge.js` 用真实 CSS 多栏排版和 `Range` 几何测量判断页界，
  不按字数硬切、不重新解析、不把页码写入数据库。页首锚点是当前页第一段
  可见文字（或图片块）的 `blockNo / offsetUtf16`；长段可以跨页（页首偏移
  落在块中间），跨包续排时按阅读范围（主文，或单个 `sourceKey + occurrence`
  附注文档）加载相邻包，主文末页不会顺延进入 EPUB 附注。
- 翻页模式在进度两侧提供可朗读的「上一页」「下一页」工具栏按钮（保留唯一
  全书百分比）；正文区域单指左滑下一页、右滑上一页。识别阈值按文档：移动
  >10 CSS px、横向位移至少纵向的 1.5 倍、松手达正文宽度 18% 才翻一页；
  短拖不翻页且不误弹工具栏，多指、pointercancel、已有选区、屏幕左右 24 px
  的系统返回区，以及从链接、脚注、按钮、图片、`.table-scroll`、`.code-block`
  开始的手势均不移交翻页。
- 翻到边界不循环：首页/末页轻提示「已是第一页」/「已到正文末尾」。
  在主文末页主动向后翻会以最后主文块的真实文字末端保存，进度显示 100%；
  阅读页与书架遵循同一规则——`0.9995` 仍显示 99%，只有进度 1.0 才显示 100%。
- 切换方式、调整字号/边距/字体、横竖屏变化都先在旧布局捕获稳定锚点，
  重排后按当前模式定位：翻页模式回到包含原句的页，滚动模式恢复原句。
  目录、书内链接、脚注的跳转和「回到刚才」走同一套按模式定位的入口；
  重新打开书籍时，先在加载提示下排版，按保存的 `locator` 定位后再显示正文。
  滚动模式下，若当前内容不足以把目标行放到屏幕顶部，会先补载后续内容。
- 翻页模式用 `scrollLeft` 逐页移动视口，尊重 `prefers-reduced-motion`；
  `ReaderState` 仍复用稳定锚点、序列号保存与旧回执拒绝，滚动模式的防抖和
  预取调度在翻页时停用，恢复滚动后重新按窗口预取。

### 排版与主题

- 跟随系统 / 日间 / 纸色 / 夜间主题；系统主题使用实时 `prefers-color-scheme` 监听。
- 字号 14–32 px（1 px 步进，钳制在中间档）、行距 1.5 / 1.75 / 2.0、
  左右边距 16 / 24 / 32 px、系统无衬线 / 衬线宋体。
- 全局偏好持久化；调整后保持阅读位置；面板内提供真实正文预览
  （当前可见段落的实时文本）与「恢复默认」。
- 适配安全区、小屏与横屏，触控目标不小于 44 px；支持
  `prefers-reduced-motion`、键盘 focus-visible、弹层焦点归还与 ARIA 语义。

### 隐私与离线

- Android 清单不声明 `INTERNET`，release 构建 `usesCleartextTraffic=false`；
  CSP 仅允许 `self`、blob/data 图片与本机 IPC，脚本为 `self` + `wasm-unsafe-eval`。
- 书库在应用私有目录：`library.db`（WAL）、`books/<uuid>/source` 不可变原件、
  `books/<uuid>/rev-N/` 索引与图片、`staging/<job-uuid>/`、`attachments/`。
- `allowBackup=false`，并配置 cloud-backup / device-transfer 排除规则；
  没有用户外置存储写权限，也没有网络或分享/导出通道。
- 移除书籍使用事务 + `pending_deletes`，启动恢复会完成未完成的清理；
  未登记的 `books/` 目录移入 `quarantine/`，不粗暴删除。
- 会话用随机 ID，关闭后失效；图片通过会话范围 blob URL 显示并在清理时撤销。
- 构建产物不包含 `.cache` 与工具链。

## 代码结构

| 位置 | 内容 |
| --- | --- |
| `crates/reader-model` | 不可依赖平台的内容模型、IPC DTO、错误类型、解析草稿结构与校验 |
| `crates/reader-formats` | TXT 编码/章节、Markdown、EPUB/ZIP、安全 XML、图片校验 |
| `crates/reader-store` | 库数据库迁移、CRUD、去重、位置、移除事务；分块索引读写 |
| `crates/reader-core` | `Core` 导入/重解码任务、会话与阅读状态、搜索、保存/恢复、图片绑定、启动恢复 |
| `ui` | Leptos CSR 界面；`bridge.js` 提供 Tauri IPC 与滚动锚点/主题等浏览器封装；`styles.css` 完整视觉样式 |
| `src-tauri` | Tauri 2 命令（20 个）、权限与能力、Android 工程 `gen/android` |
| `src-tauri/gen/android/app/src/main/java/com/shiye/reader` | `DocumentAccessPlugin.kt`（SAF 复制桥）与 `MainActivity.kt`（系统返回键 → UI） |
| `tests/fixtures` | 自造 TXT/MD/EPUB 样本（含 GB18030、UTF-16、固定版式、损坏 ZIP 等） |
| `tools/mock`, `tools/e2e_ui.mjs` | 仅用于浏览器回归的 Tauri 命令模拟器与 CDP 驱动脚本 |
| `tests/screenshots` | 手机 390×844（DPR 2）截图与 `e2e-report.json` |

核心约束：`reader-model` 与 `reader-formats` 不依赖 Tauri/Android；
`reader-core` 不依赖 UI；所有 Tauri 命令只做参数/错误映射和 `spawn_blocking`。
前端不获得任意文件路径，文件写入只使用 Rust 生成的私有目录。

## 构建环境

已验证的工具组合（Windows x64）：

- Rust 1.100.1（GNU toolchain），Rust targets：`aarch64-linux-android`（构建 APK）；
  其它已安装 target：`armv7-linux-androideabi`、`x86_64-linux-android`、`i686-linux-android`。
- Tauri CLI 2.13.1、Tauri 2.13.1、Trunk 0.22.3、`wasm-bindgen` CLI 0.2.130。
- JDK 17、Android SDK Platform `android-37.0`（Tauri 2.13 模板要求 `compileSdk 37`）、
  Build-Tools `37.0.0`、NDK `28.2.13676358`。
- Node.js 24（仅用于 CLI/测试脚本；运行时不需要 Node）。
- 浏览器回归使用系统 Chrome 159 无头模式，脚本中的 Chrome 路径可按本机调整。

Android 生成的 Gradle 工程已经随仓库提供；只有重新初始化时才需要：

```powershell
npx @tauri-apps/cli@2.13.1 android init --ci --skip-targets-install
```

### 构建界面

```powershell
trunk build --release --config ui/Trunk.toml
```

输出在 `ui/dist`（index、bridge.js、CSS、JS glue、WASM、空书架图片）。
`data-wasm-opt="0"` 避免额外下载 wasm-opt；Trunk 会提示 stripped wasm 缺少
`target_features` 自定义段，这是已知且不影响运行的警告。

### 构建 Android APK（debug / release）

先设置 `JAVA_HOME`（JDK 17）、`ANDROID_HOME`、`NDK_HOME`、Rust targets。
Tauri 会在 Gradle 内再次调用 Trunk 作为 `beforeBuildCommand`。

```powershell
$env:JAVA_HOME = 'D:\dev\jdk17\jdk-17.0.20.1+1'
$env:ANDROID_HOME = 'D:\dev\android-sdk'
$env:NDK_HOME = 'D:\dev\android-sdk\ndk\28.2.13676358'
$env:ANDROID_USER_HOME = "$PWD\.cache\android-user"   # 不要同时设置 ANDROID_SDK_HOME（Gradle 会报路径冲突）
$env:GRADLE_USER_HOME = "$PWD\.cache\gradle"
$env:CARGO_TARGET_DIR = "$env:TEMP\reader-target"      # 本机 GNU ld 不能处理中文 target 路径

npx @tauri-apps/cli@2.13.1 android build --debug --apk --target aarch64 --ci
```

debug 产物：`src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk`
（本次交付已复制到 `dist/shiye-android-debug.apk`）。

优化 release 构建（约 11.6 MB，未签名）：

```powershell
npx @tauri-apps/cli@2.13.1 android build --apk --target aarch64 --ci
# 输出：src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk
```

用本机 Android debug keystore 对这个 unsigned APK 做 v3 签名，得到可侧载的
`dist/shiye-android-release.apk`（本次交付采用此方式）：

```powershell
apksigner.bat sign `
  --ks .cache\android-user\debug.keystore `
  --ks-pass pass:android --key-pass pass:android --ks-key-alias androiddebugkey `
  --out dist\shiye-android-release.apk `
  src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release-unsigned.apk
```

该 release APK 是优化、去符号后的安装包，但签名证书仍是 **Android Debug**
（`CN=Android Debug`）；它只适合本机/内测侧载，不是可用于商店发行的生产签名。

工程说明：

- 工作区路径含中文，`src-tauri/gen/android/gradle.properties` 设置了
  `android.overridePathCheck=true`（AGP 的告警检查）。如果换机器后 aapt/Kotlin
  仍受路径影响，可把工作区放到 ASCII 路径再构建。
- 只构建 ABI 子集可改 `--target aarch64`；正式上架/发布签名需要在
  `src-tauri/gen/android` 配置自己的发布 keystore。本交付的 release APK
  使用 Android debug keystore 签名，不应直接当作商店发行包。
- 重新运行 `tauri android init` 会覆盖生成目录；该目录中的 `MainActivity.kt`、
  `DocumentAccessPlugin.kt`、清单与备份规则是本项目自己的实现。

### 其它命令

```powershell
# Rust 核心/格式测试（核心流程、格式集成、单元测试）
cargo test -p reader-model -p reader-formats -p reader-store -p reader-core

# 格式化检查（rustfmt 组件）
cargo fmt --all -- --check

# 重新生成自造样本
python tools/make_fixtures.py

# 无头浏览器 UI 回归（需要先构建 release UI；Chrome 运行需正常进程权限）
node tools/e2e_ui.mjs
```

本机为 crates.io 配了本地镜像/代理（`.cache/cargo-home`）；
该目录不随项目交付。普通联网环境按 Cargo 默认源即可。

## 测试与验证记录

### 2026-12-24：Android 首屏白屏修复（CSP）

第一次交付的 APK 在手机上安装后能打开进程，但界面一直空白。根因是
`src-tauri/tauri.conf.json` 的 `connect-src` 只写了
`ipc: http://ipc.localhost`，没有 `'self'`。Trunk 生成的启动脚本会
`fetch()` 同源的 WASM 模块，Tauri 的 CSP 因而不允许这次请求：
`Refused to connect because it violates the document's Content Security Policy`
→ `TypeError: Failed to fetch` → `TrunkApplicationStartupFailed` →
`#app` 中没有任何可渲染内容，于是页面全白。

之前的浏览器回归没有下发 CSP，所以没有暴露该问题。现在
`tools/e2e_ui.mjs` 直接读取 `tauri.conf.json` 的 CSP，并为 Trunk 内联
启动脚本补上 Tauri 会计算的 SHA-256 hash 后作为响应头强制执行：
缺少 `'self'` 的配置下测试会在 WASM 初始化阶段失败（已复现），修复后通过
（当时 38/38）。修复内容：

- `connect-src` 加入 `'self'`，并同时允许 `http://ipc.localhost` 与
  `https://ipc.localhost`（不改变默认的 `http://tauri.localhost` 应用来源）。
- 重新构建并签名 release/debug APK；本 README 下方的校验值是新包的值。
- `src-tauri/src/lib.rs`、数据库与 API 无改动。

### 2026-12-24：退出后重新打开不能回到阅读位置修复

现象：读到某处后返回书架，再点开同一本书，进度百分比保留，但首屏回到顶部。

根因是首屏恢复代码的时序：`ReaderView` 的初始加载在
`state.loading_initial == true` 时调用了 `scroll_to_anchor(locator…)`，
而这时外层视图只渲染“正在翻阅…”的启动占位，
`#reader-content [data-block]` 还不存在于 DOM，`scrollToAnchor` 直接返回
`false`；随后 `loading_initial` 才设为 `false` 渲染正文，但已经不再重试，
页面就停在顶部。`anchor_from_current()` 也用 `loading_initial` 做了门禁，
因此这一轮 `last_anchor` 还是空的，后续预取前一个 chunk 时也无法做滚动补偿。

修复：

- `load_center_chunk` 成功后先把 `loading_initial` 置为 `false`，让正文
  DOM 真正挂载，再等待一帧时间后按 locator 恢复滚动；之后才捕获锚点、
  confirm_open 与预取相邻块。
- 从已保存位置继续阅读时不再显示顶部的启动进度提示，避免胶囊遮挡恢复后的首行。
- E2E 的 mock `close_book` 现在和真实 Rust 后端一样持久化 `finalPosition`
  （之前 mock 忽略它，使问题被掩盖），并新增“退出→重新点开→读取锚点
  仍为原块”的回归检查。修复前该检查失败（重新打开后看到 block 0 / 顶部），
  修复后为 **39/39 检查通过**。

### 2026-12-24：技术文档 1.1「阅读方式」实现与验证

- Rust：新增 `ReadingMode` 与 `ReaderPreferences.readingMode` 默认值，以及
  `reading_mode_preferences_upgrade_and_round_trip` 测试（旧 JSON 缺字段、
  损坏字段单独修复、主题/字号/字体保留、paged 往返与序列化）。
  core 流程测试为 **8 个通过**；formats 测试包含后续 EPUB 封面页修复新增用例，
  当前为 **11 个集成测试 + 1 个 XML 单元测试通过**。
- UI：排版面板在 EPUB/TXT 显示「阅读方式」；Markdown 隐藏该控件并强制滚动，
  其「恢复默认」保留全局 readingMode。设置写入改为单一 worker 串行合并，
  最新快照覆盖待写快照，旧回执不会覆盖新字号或模式。
- 翻页实现：`ui/bridge.js` 增加真实多栏测量与 `pagedRestore / pagedAnchor /
  pagedGo / pagedState`；分页不重解析、不重建索引、不写页码；每页锚点来自
  当前栏首可见文字的 `blockNo / offsetUtf16`，长段页界可以落在块中间。
  仅加载同阅读范围的相邻包（主文或同一附注文档），主文末页不进入 EPUB 附注；
  翻页窗口超过 9 个包时裁剪并重新定位当前锚点。
- 交互：底部工具条在进度两侧显示「上一页」「下一页」；正文单指横滑阈值
  >10 px 且横向 ≥ 纵向 1.5 倍，松手达正文宽度 18% 才翻页；短拖不翻页也不
  误弹工具条；边缘返回区、链接、脚注、按钮、图片、表格/代码滚动区、
  多指/有选区/pointercancel 全部交回原控件。边界提示「已是第一页」/
  「已到正文末尾」，不循环；到达主文末页主动向后翻会保存真实末块文字末端，
  进度成为 1.0；阅读页与书架的百分比统一为 0.9995 仍 99%、1.0 才 100%。
- 模式切换、字号变化、目录/书内链接/附注、`perform_return`、旋转均按当前
  方式重新定位当前句；首次打开仍严格遵守“先移除 loading 占位、挂载正文、
  再测量/恢复”。翻页偏好与精确锚点在退出/重开后均保留。
- E2E 回归扩展到 **85/85 检查通过**（含 CSP 强制、原有滚动流程与下列新增项）：
  EPUB 从滚动切翻页仍见原句、CSS 多栏真实页宽/页数、前后翻页回到同一锚点、
  左右滑手势及合成点击抑制、退出重开恢复翻页模式与精确页锚点、
  跨 chunk 边界继续翻页并加载下一主文包、超长段落页界落在块内偏移、
  切回滚动仍见原句；TXT 共用 paged 偏好并翻页；Markdown 强制滚动且复位
  不清除 paged。

### 2026-12-24：翻页响应与稳定性优化

用户反馈 EPUB 左右翻页反应慢、页面会抖。处理如下：

- **去掉平滑滚动等待**：旧实现调用 `scrollTo({ behavior: "smooth" })` 并等待
  `scrollend`/420 ms 超时，再加两层 `requestAnimationFrame` 后才提交锚点并解除
  `turning` 锁；中途还会露出中间栏。现在一次翻页是原子的 `scrollLeft` 跳转到
  目标栏并立即返回（同一微任务内完成），页面落位后没有任何动画帧/定时器再移动它，
  因此不会再出现滑动中的半页、回弹或抖动。
- **快速页首锚点**：旧 `pagedAnchor()` 对已加载正文的每个文本节点做
  `Range.getClientRects()` 扫描。新增 `caretRangeFromPoint` 快速路径（取当前栏
  左上探针、验证落在可见页内、在同一行内找最左字符），异常布局自动回退到原
  穷举扫描。浏览器回归逐页对比快路径与穷举扫描的 `blockNo / offsetUtf16`
  完全一致（包括跨长段、块内偏移 > 0 的页）。
- **保存不阻塞翻页**：`queue_paged_save` 用单一后台 worker 串行写入当前稳定锚点，
  翻页任务不再 `await save_current` 才解除锁；快速连续翻页只保留最新锚点待写，
  不会并发提交相同序号，也不影响立即显示的新页。
- **缩短边界停顿**：paged 模式下取下一页包、前插包、窗口裁剪后的重定位等待由
  56/36 ms 降到 0 ms（同一任务里的 DOM 更新完成后立刻按锚点复位），从而减少到
  包边界或窗口裁剪时的闪动。
- 浏览器实测（Chrome headless，390×844）：旧路径点击后至少要等 420 ms 的平滑
  滚动上限；新路径按钮点击到目标栏落位约 **1–3.4 ms**（一个微任务），
  快速锚点平均约 0.1–0.4 ms（测试 DOM 中穷举扫描约 0.8–1 ms；真实 WebView 的
  文本节点扫描更贵，快速路径收益更明显）。E2E 新增“单击任务内立即换页”和
  “快/慢锚点一致”两项检查，当前全套 **85/85 检查通过**（含后续章名页、页尾预取与首帧定位回归）。

### 2026-12-24：部分 EPUB 导入失败修复（纯图片封面页 / 实体二次解码）

用户提供的《马伯庸作品合集》EPUB 为 10.75 MiB，低于 200 MiB 上限；导入失败
不是大小限制或目录缺失，而是解析器的两处问题：

- `content.opf` 的 spine 前部及 23 册之间共有 22 个只含
  `<svg><image/></svg>` 的封面/扉页。解析器有意跳过 SVG，却把“主文章节
  没有可显示 block”当作致命错误，第一页就报“第 1 节没有可显示的正文”。
  现在改为跳过无正文的章节并记录 warning；目录解析会忽略只指向这些页的条目。
- `text/part0193_split_004.html` 中的 `M&amp;M` 先被 quick-xml 解码成 `M&M`，
  旧的后处理又把结果里的 `&` 当作实体起点，报“XML 实体缺少分号”。现在启用
  quick-xml 的 `escape-html` 并只在解析时解码一次，正文和属性均适用。

- 新增 `reader-formats` 回归测试（包含 SVG 纯图片封面页及
  `&amp;` / `&mdash;` 实体）；核心 Rust 测试 20 项全部通过。
- 用用户原文件做临时 `reader-core` 全流程导入验证（原 EPUB 未改动）：导入
  Ready，513 个有效正文 source、64,019 blocks、518 条可解析目录；能正常打开
  并读取首块正文。
- 修复后重新构建并签名 release/debug APK（大小与 SHA-256 见下方交付表）。

### 2026-12-25：修复章名/章首页在左右翻页中的错位与内容缺失

用户反馈 EPUB 左右翻页时，只要某页以“章名 + 章节开头”起页，就会出现内容
消失在屏外、左侧露出上一栏半截文字；回到书架再进入时也能复现。

- **根因**：CSS 多栏的溢出列不包含右侧页边距。最后一栏的 `scrollWidth`
  只有 `左页边距 + n*栏宽 + (n-1)*栏距`，于是
  `maxScroll = (n-1)*step - 左页边距`，比对齐最后一栏所需的
  `(n-1)*step` 少了 24 px。浏览器把 `scrollLeft` 钳制在 346 px（目标 370 px），
  导致最后一栏左侧露出 24 px 的上一栏文字、右缘被裁切，正文与章名整栏
  右移错位。新打开/重新进入只加载锚点所在包，或目录/链接跳到章名时，如果
  目标恰是当前已加载内容的最后一栏（章首页很常见），就会触发；
  这与排版或正文数据无关，内容并未丢失。
- **修复**：在翻页容器里加一个零视觉影响的哨兵元素
  `#paged-right-margin`；`bridge.js` 从 `#reader-content.scrollWidth` 计算
  `pageCount`（不再受哨兵影响），并将哨兵放在最后一栏之后，
  宽度取实测的页面左原点（手机为 24 px，也兼容平板上限宽居中）。
  这样 `scrollWidth` 恰好包含尾边距，最后一页也能像其他页一样对齐到
  同一个 x 原点。翻页、目录跳转、重开、切回滚动全部复用既有锚点入口，
  不需要改正文索引或数据库。
- **回归**：mock EPUB 在包 1 的第二页加入一个真正的块内标题
  「间章 桥头的灯」（`data-block=19`，目录可跳转）。E2E 先跳到它，
  断言 `scrollLeft === pageIndex * step`、章名左缘等于正文左原点；
  退出重开后再次断言相同几何；修复前实测 `scrollLeft=346`
  （目标 370）、章名 `left=48`（目标 24），修复后分别为 370 / 24。
  E2E 从 73 项扩展到 **85/85 全部通过**（含后续页尾预取与首帧定位回归）。

### 2026-12-25：修复翻到页尾出现大片空白、再翻回来才补齐

用户反馈截图（12:05）：某页前半段是上一章结尾，下半页大片空白；实际那里
应当是“第四章 + 第四章开头”。翻到下一页正常，再翻回这一页内容就完整了。

- **根因**：翻页模式只绘制已加载 chunk 的列，此前只在用户试图越过最后一页
  时才取下一包。到达“当前已加载内容的最后一页”时，下一包还没加载，
  该页便按已加载内容提前结束而留下空白；下一拍触发取包并翻到下一页，
  再返回时下一包已经进来了，所以同一页又显示完整。EPUB 的 chunk 边界
  很容易落在章名/章首附近，于是常表现为新一章的标题和开头“消失”。
- **修复**：翻页模式在当前页到达已加载末尾前 **两页以内** 时，后台预取
  `last.next` 这一包：新加 `prefetch_paged_next`，并在阅读锚点更新后
  触发。只接受同阅读范围的包（主文不会带进附注），与取包/“没有下一页”
  状态去重。追加的是当前已加载内容右侧的新列，不改变当前 `scrollLeft`、
  当前锚点和当前页内容；因此最后一页会直接按真实后续内容排满，
  不需要再翻一页触发加载。打开、重开、目录/链接跳转、恢复阅读位置都会经过
  同一个锚点 Effect，同样会自动预取。
- **回归**：标题页测试中，跳到“间章 桥头的灯”（当前加载内容的最后一栏）后，
  断言下一包已在后台加入（chunk 数 > 1），且下一章的 `data-block=24`
  标题已实际出现在**当前页**的剩余区域；退出重开后再次断言。修复前这两个
  检查都会因下一包尚未加载而失败。E2E 最终 **85/85 全部通过**。

### 2026-12-26：打开书籍首帧直达上次阅读位置（修复先闪章首再滚动）

用户反馈：点击书名进入阅读器时，正文会先闪现某一章章首／本节开头，等挂载
完成后才滚动到保存的位置。现在定位完成之前不显示正文，正文第一次可见时
就已经落在上次阅读位置。

- 初始加载／重载期间 `#reader-scroll` 带 `is-restoring`（`visibility: hidden`），
  `loading_initial` 同时阻止滚动与保存处理。首包加载后先让 `<For>` 挂载块，
  `tick().await` 让 DOM 可测量，再按保存的 locator 恢复：翻页模式用
  `paged_restore` 直接对齐到保存页，滚动模式用 `restore_initial_scroll`
  把保存的块／UTF-16 偏移置顶；定位完毕后 `loading_initial` 才置 `false`，
  所以第一次绘制不会出现首章内容再跳动。
- 慢加载也按同一顺序：初始加载使用 `spawn_local_scoped_with_cancellation`，
  重载会取消旧任务；滚动恢复若遇到“保存行在 chunk 尾部、尚未到最大可滚动
  位置”，会沿 `next` 补挂后续 chunk（受窗口上限约束）后继续用**原始 locator**
  定位，不用被截断的临时滚动位置。只有恢复失败才回到本节开头并提示。
- 回归新增 `reopenFrames`：从点击任务开始，在正文可见后的连续 8 个
  `requestAnimationFrame` 中采样。滚动模式逐帧比较 `captureAnchor()` 的
  `blockNo / offsetUtf16` 与退出时保存的可见行；翻页模式逐帧比较
  `pagedAnchor()` 是否就是保存的标题页。正常加载与模拟慢加载两轮均为
  **85/85 检查通过**，不再出现“先章首、再跳回”的首帧闪烁。

### 自动测试（2026-12-23）

- `cargo test -p reader-model -p reader-formats -p reader-store -p reader-core`：
  **通过**。`reader-core/tests/flows.rs` **8 个**流程测试（含 1.1 偏好测试）；
  `reader-formats/tests/formats.rs` 11 个格式测试；`reader-formats` lib 单元测试 1 个；其它 lib 单元测试 0 个。
- `cargo fmt --all -- --check`：**通过**（安装 rustfmt 后）。
- 修正了 3 个在 UI 联调中发现、单靠编译/单测发现不了的问题：
  Leptos→Tauri 的参数曾被 serde-wasm-bindgen 序列化成 JS `Map` 而非普通对象；
  `BlockKind`/`Inline` 枚举内多词字段曾使用 snake_case，与 DTO 的 camelCase
  契约不一致；排版面板字号步进器属性里的比较表达式被 view 宏误解析。
  均已修复并有浏览器回归覆盖（最后两项已由重新构建的 UI 执行验证）。

### 浏览器 UI 回归

`node tools/e2e_ui.mjs` 在 Chrome headless（390×844，DPR 2）中对
`ui/dist` 和 `tools/mock/mock-tauri.js` 驱动的模拟 Tauri 后端运行：
**85/85 检查通过**，控制台零未捕获错误。测试服务器会下发由
`tauri.conf.json` 生成的 CSP（含 Tauri 对 Trunk 内联脚本计算的
SHA-256 hash），以免再次漏掉 WASM `fetch` 被 CSP 拦截这类白屏问题。覆盖：

- 书架、搜索、无结果、导入入口；
- 打开阅读、点击唤出/隐藏工具条、单一百分比；
- 排版面板、主题切换（夜间）、字号步进与保存、面板保持打开；
- 目录加载/高亮/跳转、跳转后工具条隐藏；
- 合法图片 blob URL 显示、远程图片占位、向上/向下分块加载；
- 行内链接跳转、「回到刚才」并恢复跳转前的可见锚点；
- 返回书架后章节与进度条刷新；
- 退出书籍后重新点开，逐帧检查正文最初可见的 8 帧。滚动模式验证分块末段的
  块号与 UTF-16 偏移，翻页模式验证直接显示保存的标题页；
- 1.1 阅读方式：EPUB/TXT 选择左右翻页、工具栏翻页/滑动手势、边界加载下一包、
  长段跨页、翻页模式重开恢复与切回滚动、Markdown 隐藏选择器并保留全局偏好；
- 章名/章首页对齐：块内标题位于已加载内容的最后一栏时，目录跳到它、退出重开
  都检查 `scrollLeft === pageIndex * step` 与章名左缘等于正文左原点（无上一栏残影）；
- 页尾预取：到达已加载内容末尾前两页内即后台取下一同范围包，章名页的剩余区域
  直接排入下一章标题/开头，不需要再翻一页触发加载；
- 导入进度 → 编码确认（GB18030 可读 / UTF-8 乱码切换 / 确认）→
  索引 → 自动打开新书 → 书架新增 1 本；
- 书籍菜单、移除确认文案、取消保持、确认移除、移除后消失；
- 空书架插图加载成功（回归 Trunk 未复制图片导致 404）。

截图在 `tests/screenshots/`，机器可读结果在
`tests/screenshots/e2e-report.json`。该测试验证的是 Leptos/WASM/JS 桥和 CSS，
**不替代真实 Android WebView 验收**（见下文）。

### Android 构建

- 用 Tauri CLI 2.13.1 + Gradle 9.9.2 + JDK 17 + Android SDK 37.0
  **成功构建** aarch64 debug APK（`assembleDebug`）和 release 优化构建
  （`assembleRelease`，Gradle 输出 unsigned APK 后用上述 `apksigner` 做 v3 签名）。
- 生成工程中的 Kotlin 原生桥、清单备份规则、移除网络权限与返回键回调
  已编译进 APK。
- `aapt dump badging`（两个 APK 一致）：包名 `com.shiye.reader`、版本 `0.1.0`(1)、
  `minSdkVersion 29`、`targetSdkVersion 37`、标签「拾页」、
  启动 Activity `com.shiye.reader.MainActivity`；权限列表只有应用自签名的
  `com.shiye.reader.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION`，
  没有 `INTERNET` 或 `ACCESS_LOCAL_NETWORK`。
- 合并后的清单：`allowBackup=false`、`fullBackupContent=false`、
  `dataExtractionRules` 存在；`usesCleartextTraffic` 在 debug 为 `true`
  （模板为调试工具链保留），在 release 为 `false`。
- release `apksigner verify --verbose`：**通过**，APK Signature Scheme v3，
  1 个 signer，证书为 `CN=Android Debug`（开发侧载用途，非商店签名）。
- 两个 APK 的 `zipalign -c -P 16 -v 4` 与 ZIP 完整性（`zipfile.testzip`）均通过。
- **未完成**：真机/模拟器上的安装启动、SAF 选择与复制、Android 返回键、
  WebView 实际滚动/图片显示/性能。此开发机没有可用的硬件加速模拟器，
  也没有连接真机；这些项目在交付说明中明确标为待验收，而不是“已验证”。
- **未做**正式发布签名（生产 release keystore）、AAB、多 ABI 打包验证或
  Play 商店打包。

### 本次交付的 APK

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| `dist/shiye-android-release.apk`（主交付，优化 + debug 证书 v3 签名） | 11,790,424 字节 | `E538EF5A27D6D0EF7C12014C5872ECC034026070ADED85600EA9D8E3951A5DC9` |
| `dist/shiye-android-debug.apk`（调试备用，含调试符号，体积很大） | 395,691,657 字节 | `56A26679AC8FFB9639BBACCD6D54C31F1D88507ED90BC63F75C8CD0F62A2718C` |

两个 APK 都是 arm64-v8a（aarch64）单 ABI，供支持 64 位 ARM 的 Android 10+
设备侧载。换机前请重新核对 SHA-256。release APK 未包含任何网络权限，
且字符集/图片/索引代码路径与 debug 构建相同；两者均未在真机上手测。

## 已知限制（与设计文档一致或有意缩减）

- 仅 Android 首版；没有 iOS、桌面端运行验证、云同步、账号、导入导出。
- 仅 MD / TXT / EPUB；不支持 PDF、MOBI、DOCX、HTML 文件格式。
- 不提供书内全文检索、批注/高亮、朗读、自动翻页；书架搜索只查书名。
- EPUB 不执行自带 CSS；固定版式、加密/DRM、脚本与隐藏内容不支持或拒绝。
  Markdown 原始 HTML 只当文本，不渲染；外部链接只复制，不打开。
- 表格采用横向滚动而不是小屏重排；代码块横向滚动、保留空白。
- 左右翻页仅适用于 EPUB / TXT；Markdown 始终连续滚动。翻页页界不写入数据库，
  每次换字号、边距、横竖屏或恢复阅读位置都重新测量。
- 1.1 翻页的自动化覆盖是 Chrome headless 的 390×844 视口：真机 WebView 上的
  CSS 多栏分页、滑动边缘手势、选字、旋转及超长代码/宽表/超高图片的分页仍待
  真机验收；目前超高不可拆块使用浏览器分栏的默认行为，尚未为每一块单独做
  “内部滚动区 + 明确翻页按钮”的专门处理。
- 本地 Markdown 图片不会自动从原目录读取（系统选择器只授予单文件访问）；
  每张本地图片通过「选择图片」显式绑定，绑定后存入私有 `attachments`。
- 只有 manifest 明确声明的封面才算封面；没有“从第一页自动生成封面”。
- TXT 章节识别是启发式；无匹配时退化为全文或位置条目。
- 导入任务与部分 UI 状态保存在内存；应用被系统杀进程后，未完成导入的暂存由启动恢复清理。
- 系统返回键经过 Kotlin 回调到 JS，再由 UI 决定关闭弹层/返回书架/退出；
  真机上的返回手势细节尚未手测。
- release APK 已经过优化并可侧载，但使用公共 Android debug keystore 签名；
  仅用于验收，不适合正式分发。

## 进一步核对

- [技术设计文档](./Rust手机阅读器技术设计.md)
- 关键实现入口：
  [`crates/reader-core/src/lib.rs`](./crates/reader-core/src/lib.rs)、
  [`ui/src/reader.rs`](./ui/src/reader.rs)、
  [`src-tauri/src/commands.rs`](./src-tauri/src/commands.rs)、
  [`DocumentAccessPlugin.kt`](./src-tauri/gen/android/app/src/main/java/com/shiye/reader/DocumentAccessPlugin.kt)、
  [`MainActivity.kt`](./src-tauri/gen/android/app/src/main/java/com/shiye/reader/MainActivity.kt)。
