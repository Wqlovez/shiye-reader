/*
 * Browser-only mock of the Tauri command contract. Used by the headless UI
 * regression script; never bundled into the application.
 */
(function () {
  "use strict";
  const PREF_KEY = "shiye_mock_prefs";
  window.__mockCalls = window.__mockCalls || [];
  const now = () => Date.now();
  const prefs = JSON.parse(localStorage.getItem(PREF_KEY) || "null") || {
    theme: "system",
    fontSize: 19,
    lineHeight: 1.75,
    margin: 24,
    font: "system",
    readingMode: "scroll",
  };
  const state = {
    prefs,
    books: [
      {
        id: "book-epub",
        format: "epub",
        title: "江南日记",
        author: "林溪",
        encoding: null,
        sizeBytes: 4281360,
        revision: 1,
        importedAt: now() - 86400000 * 6,
        lastOpenedAt: now() - 3600000,
        hasCover: false,
        hasProgress: true,
        progress: 0.42,
        chapterTitle: "第三章 雨后的石桥",
      },
      {
        id: "book-md",
        format: "md",
        title: "Rust 学习笔记",
        author: "陈墨",
        encoding: "utf-8",
        sizeBytes: 184320,
        revision: 1,
        importedAt: now() - 86400000 * 4,
        lastOpenedAt: now() - 7200000,
        hasCover: false,
        hasProgress: true,
        progress: 0.12,
        chapterTitle: "模式匹配",
      },
      {
        id: "book-txt",
        format: "txt",
        title: "山中来信",
        author: null,
        encoding: "gb18030",
        sizeBytes: 358122,
        revision: 1,
        importedAt: now() - 86400000 * 2,
        lastOpenedAt: null,
        hasCover: false,
        hasProgress: false,
        progress: 0,
        chapterTitle: null,
      },
    ],
    sessions: new Map(),
    positions: {},
    contents: {},
    jobs: new Map(),
    toc: {},
    importCount: 0,
    redecodeCount: 0,
  };
  if (new URLSearchParams(location.search).has("empty")) {
    state.books = [];
  }
  let sessionCounter = 0;
  let importJobCounter = 0;
  let sequenceTick = 0;

  const text = (value, style) => ({
    kind: "text",
    text: value,
    style: style || undefined,
  });
  const link = (value, targetId) => ({ kind: "link", text: value, targetId });
  const paragraph = (no, inlines) => ({ no, kind: "paragraph", inlines });
  const heading = (no, level, value) => ({
    no,
    kind: "heading",
    level,
    inlines: [text(value)],
  });
  const listItem = (no, marker, checked, value) => ({
    no,
    kind: "list_item",
    ordered: false,
    depth: 0,
    marker,
    checked,
    inlines: [text(value)],
  });
  const inlineText = (inline) => {
    if (!inline) return "";
    switch (inline.kind) {
      case "text":
      case "link":
        return inline.text || "";
      case "footnote_ref":
        return inline.label || "";
      case "image":
        return "\uFFFC";
      default:
        return "";
    }
  };
  const canonical = (block) => {
    switch (block.kind) {
      case "heading":
      case "paragraph":
      case "quote":
      case "list_item":
        return (block.inlines || []).map(inlineText).join("");
      case "code":
        return block.text || "";
      case "table": {
        const lines = [];
        if (block.header && block.header.length) {
          lines.push(block.header.map((cell) => cell.map(inlineText).join("")).join("\t"));
        }
        for (const row of block.rows || []) {
          lines.push(row.map((cell) => cell.map(inlineText).join("")).join("\t"));
        }
        return lines.join("\n");
      }
      case "image":
        return "\uFFFC";
      default:
        return "";
    }
  };
  const units = (block) => Math.max(1, canonical(block).length);

  function buildEpub() {
    const blocks = [];
    let no = 0;
    const chapterAt = {
      0: "第一章 清晨",
      24: "第二章 雨后的石桥",
      48: "第三章 归途",
      60: "附注 小船",
    };
    for (let i = 0; i < 72; i++) {
      if (i === 0) {
        blocks.push(heading(no++, 1, "第一章 清晨"));
      } else if (i === 1) {
        blocks.push(
          paragraph(no++, [
            text("清晨的雨停下了，"),
            text("窗外的青石路", { italic: true }),
            text("还留着水光。走到桥头时，远处的钟刚好敲过六下。"),
            link("听，钟声里藏着一段旧事。", "toc-bridge"),
          ]),
        );
      } else if (i === 2) {
        blocks.push(paragraph(no++, [text("桥下停着一条小船，船篷上落满了细碎的白花。赶早的人撑伞经过，脚步声落进湿漉漉的石板缝里。")]));
      } else if (i === 3) {
        blocks.push({ no: no++, kind: "quote", inlines: [text("雨声渐远，石桥如旧。人走得太快，便看不见路边的花。") ] });
      } else if (i === 4) {
        blocks.push(listItem(no++, "•", true, "带一把伞"));
      } else if (i === 5) {
        blocks.push(listItem(no++, "•", false, "带一枚邮票"));
      } else if (i === 6) {
        blocks.push({
          no: no++,
          kind: "code",
          language: "rust",
          text: 'fn morning() {\n    let rain = "停了";\n    println!("雨{rain}，青石路还亮着。");\n}',
        });
      } else if (i === 7) {
        blocks.push({
          no: no++,
          kind: "table",
          align: ["left", "right", "center"],
          header: [[text("地点")], [text("用时")], [text("备注")]],
          rows: [
            [[text("石桥")], [text("20 分钟")], [text("雨后湿滑")]],
            [[text("山门")], [text("1 小时")], [text("记得带水")]],
          ],
        });
      } else if (i === 8) {
        blocks.push({
          no: no++,
          kind: "image",
          resourceId: null,
          alt: "江桥速写",
          remote: true,
          bindable: false,
        });
      } else if (i === 9) {
        blocks.push(paragraph(no++, [text("走到石桥的另一头，可以看见渡口；"), { kind: "footnote_ref", label: "1", targetId: "toc-note" }]));
      } else if (i === 10) {
        blocks.push(paragraph(no++, [text("木牌上写着：桥下的小船只在晴日摆渡。")]));
      } else if (i === 11) {
        blocks.push(paragraph(no++, []));
      } else if (chapterAt[i]) {
        blocks.push(heading(no++, i === 60 ? 3 : 2, chapterAt[i]));
      } else if (i === 25) {
        blocks.push(paragraph(no++, [text("桥栏上的青苔被雨洗得发亮。有人把一只纸船放在石阶边，船上写着“平安”两个字。")]));
      } else if (i === 28) {
        blocks.push({
          no: no++,
          kind: "image",
          resourceId: "img-ok",
          alt: "石桥速写",
          width: 120,
          height: 120,
          remote: false,
          bindable: false,
        });
      } else if (i === 30) {
        let long = "";
        for (let n = 0; n < 120; n++) {
          long += `这是长段里的第${n + 1}句。风从河面吹过来，带着水草与稻草的清气，石阶上的水光慢慢流向桥下。（长 ${n + 1}）`;
        }
        blocks.push(paragraph(no++, [text(long)]));
      } else if (i === 35) {
        blocks.push(
          paragraph(no++, [
            text("回忆到这里，又想起清晨的钟声。"),
            link("回到石桥那一段", "toc-bridge"),
          ]),
        );
      } else if (i === 19) {
        blocks.push(heading(no++, 2, "间章 桥头的灯"));
      } else if (i === 60) {
        blocks.push(heading(no++, 3, "附注 小船"));
      } else if (i === 66) {
        blocks.push(paragraph(no++, [text("附注里写着：摆渡人姓沈，在桥下住了四十年。这些文字不计入主文进度。")]));
      } else {
        const chapter = i < 24 ? "清晨" : i < 48 ? "石桥" : i < 60 ? "归途" : "附注";
        const sentences = [
          `这是${chapter}里的一段闲笔。风从河面吹过来，带着水草与稻草的清气。`,
          "石板路上的水洼映着天色，像一块块安静的镜子。",
          "过了石桥，巷子变窄，两边的人家把花盆摆到了门槛外。",
          "卖豆腐的老人推着车慢慢走过，木轮发出吱呀吱呀的声响。",
          "远处传来学校的铃声，惊起屋檐下的一小群麻雀。",
        ];
        blocks.push(paragraph(no++, [text(sentences[i % sentences.length] + `（${i}）`)]));
      }
    }
    // make sure the special blocks at fixed indices exist even when i was consumed above
    for (const index of [0, 24, 48, 60]) {
      if (!blocks.some((b) => b.kind === "heading" && b.level <= 2 && b.inlines[0].text === chapterAt[index])) {
        // fall back: push at the end is not position-correct, but content remains readable
      }
    }
    // Ensure TOC target block numbers map to actual heading blocks.
    const tocDefs = [
      { title: "第一章 清晨", targetId: "toc-h1", depth: 0, wanted: blocks.find((b) => b.kind === "heading" && b.inlines[0].text === "第一章 清晨")?.no ?? 0 },
      { title: "间章 桥头的灯", targetId: "toc-lamp", depth: 0, wanted: blocks.find((b) => b.kind === "heading" && b.inlines[0].text === "间章 桥头的灯")?.no ?? 19 },
      { title: "第二章 雨后的石桥", targetId: "toc-bridge", depth: 0, wanted: blocks.find((b) => b.kind === "heading" && b.inlines[0].text === "第二章 雨后的石桥")?.no ?? 24 },
      { title: "第三章 归途", targetId: "toc-home", depth: 0, wanted: blocks.find((b) => b.kind === "heading" && b.inlines[0].text === "第三章 归途")?.no ?? 48 },
      { title: "附注 小船", targetId: "toc-note", depth: 1, wanted: blocks.find((b) => b.kind === "heading" && b.inlines[0].text === "附注 小船")?.no ?? 60 },
    ];
    return { title: "江南日记", author: "林溪", format: "epub", blocks, tocDefs };
  }

  function buildSimple(title, author, format, chapterNames) {
    const blocks = [];
    let no = 0;
    const totalChapters = chapterNames.length;
    const tocDefs = [];
    for (let c = 0; c < totalChapters; c++) {
      tocDefs.push({ title: chapterNames[c], targetId: `toc-${c}`, depth: 0, wanted: no });
      blocks.push(heading(no++, 2, chapterNames[c]));
      blocks.push(
        paragraph(no++, [
          text(`${title} · ${chapterNames[c]}。`),
          text("书页轻轻翻过，字句像山间的路，慢慢把人带到更远的地方。", { italic: true }),
        ]),
      );
      for (let i = 0; i < 6; i++) {
        blocks.push(
          paragraph(no++, [
            text(
              `这是${chapterNames[c]}的第 ${i + 1} 个小节。窗外的光影移过桌面，茶凉了又续，书里的故事还在继续。`,
            ),
          ]),
        );
      }
      blocks.push({ no: no++, kind: "quote", inlines: [text("把读到的好句子留在心里，比留在屏幕上更久。")] });
      blocks.push(paragraph(no++, []));
    }
    return { title, author, format, blocks, tocDefs };
  }

  function contentFor(bookId) {
    let content = state.contents[bookId];
    if (content && content.chunks) return content;
    if (!content) {
      if (bookId === "book-epub") content = buildEpub();
      else if (bookId === "book-md")
        content = buildSimple("Rust 学习笔记", "陈墨", "md", ["所有权", "借用", "模式匹配", "错误处理", "迭代器"]);
      else if (bookId === "book-txt")
        content = buildSimple("山中来信", null, "txt", ["开篇", "山路", "雨后", "灯下"]);
    }
    if (content) {
      const chunkSize = 12;
      const chunks = [];
      let mainStart = 0;
      for (let i = 0; i < content.blocks.length; i += chunkSize) {
        const part = content.blocks.slice(i, i + chunkSize);
        const mainUnits = part.reduce((sum, block) => sum + units(block), 0);
        chunks.push({
          chunkNo: chunks.length,
          sourceKey: content.format === "epub" ? `OPS/Text/ch${Math.floor(i / 24) + 1}.xhtml` : "main",
          occurrence: 0,
          isMain: !(i >= 60 && content.format === "epub"),
          prev: chunks.length > 0 ? chunks.length - 1 : null,
          next: null,
          blocks: part,
          mainStart,
          mainUnits,
          totalUnits: 0,
        });
        mainStart += mainUnits;
      }
      // zero main units for the auxiliary section (last chunk of epub is not main)
      let acc = 0;
      for (const chunk of chunks) {
        if (chunk.isMain) {
          chunk.mainStart = acc;
          acc += chunk.mainUnits;
        } else {
          chunk.mainStart = acc;
          chunk.mainUnits = 0;
        }
      }
      chunks.forEach((chunk, index) => {
        chunk.next = index + 1 < chunks.length ? index + 1 : null;
        chunk.totalUnits = acc;
      });
      content.chunks = chunks;
      const tocMap = {};
      content.toc = content.tocDefs.map((def, index) => {
        tocMap[def.targetId] = { blockNo: def.wanted };
        return {
          ordinal: index,
          depth: def.depth,
          title: def.title,
          targetId: def.targetId,
          blockNo: def.wanted,
        };
      });
      content.tocMap = tocMap;
      content.totalUnits = acc;
      state.contents[bookId] = content;
    }
    return content;
  }

  function chunkForBlock(content, blockNo) {
    return content.chunks.find((chunk) => chunk.blocks.some((block) => block.no === blockNo)) || content.chunks[0];
  }
  function chapterFor(content, blockNo) {
    const entries = content.toc.filter((entry) => entry.blockNo <= blockNo);
    return entries.length ? entries[entries.length - 1].title : null;
  }
  function fail(code, detail) {
    return Promise.reject({
      code,
      phase: "mock",
      retryable: false,
      detail: detail || undefined,
    });
  }
  function snapshot(job) {
    return JSON.parse(JSON.stringify(job.snapshot));
  }
  function bump(job, mutate) {
    mutate(job.snapshot);
    job.snapshot.eventNo = (job.snapshot.eventNo || 0) + 1;
  }
  function cardFromBook(book) {
    const position = state.positions[book.id];
    return {
      ...book,
      hasProgress: !!position,
      progress: position ? position.progress : 0,
      chapterTitle: position ? position.chapterTitle : book.chapterTitle,
    };
  }

  const encodings = {
    gb18030: "第一章 山城旧事\n\n雾从江面升起来，石阶上还留着昨夜的水光。",
    gbk: "第一章 山城旧事\n\n雾从江面升起来，石阶上还留着昨夜的水光。",
    big5: "第一章 山城舊事\n\n霧從江面升起來，石階上還留著昨夜的水光。",
    "utf-8": "绗竴绔?灞卞煄鏃т簨\n\n闆句粠姹熼潰鍗囪捣鏉ワ紝鐭抽樁涓婅繕鐣欑潃...",
  };

  async function invoke(cmd, args) {
    args = args || {};
    window.__mockCalls.push({ cmd, args, t: Date.now() });
    switch (cmd) {
      case "get_settings":
        return { ...state.prefs };
      case "save_settings": {
        state.prefs = args.preferences;
        localStorage.setItem(PREF_KEY, JSON.stringify(state.prefs));
        return { ...state.prefs };
      }
      case "list_books": {
        const needle = (args.query || "").trim().toLowerCase();
        const filtered = state.books
          .filter((book) => !needle || book.title.toLowerCase().includes(needle))
          .map(cardFromBook);
        return { books: filtered, nextCursor: null, total: filtered.length };
      }
      case "get_cover":
        return new ArrayBuffer(0);
      case "open_book": {
        const book = state.books.find((item) => item.id === args.bookId);
        if (!book) return fail("NOT_FOUND");
        const content = contentFor(book.id);
        const sid = `mock-session-${++sessionCounter}`;
        state.sessions.set(sid, { bookId: book.id, revision: book.revision, lastSeq: 0 });
        const pos = state.positions[book.id];
        const locator = pos ? pos.locator : null;
        const firstChunk = locator ? chunkForBlock(content, locator.blockNo).chunkNo : 0;
        const chapterTitle = locator ? pos.chapterTitle : content.toc.length ? content.toc[0].title : null;
        return {
          sessionId: sid,
          bookId: book.id,
          title: book.title,
          author: book.author,
          format: book.format,
          revision: book.revision,
          locator,
          firstChunk,
          totalUnits: content.totalUnits,
          chapterTitle,
          warnings: [],
        };
      }
      case "confirm_open": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        const book = state.books.find((item) => item.id === session.bookId);
        if (book && !book.lastOpenedAt) book.lastOpenedAt = now();
        else if (book) book.lastOpenedAt = now();
        return null;
      }
      case "get_chunk": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        const content = contentFor(session.bookId);
        const chunk = content.chunks[args.chunkNo];
        if (!chunk) return fail("INVALID_INPUT", "chunk out of range");
        return JSON.parse(JSON.stringify(chunk));
      }
      case "get_toc": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        const content = contentFor(session.bookId);
        return { entries: content.toc, nextCursor: null, total: content.toc.length };
      }
      case "resolve_target": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        const content = contentFor(session.bookId);
        const target = content.tocMap[args.targetId];
        if (!target) return fail("INVALID_TARGET");
        const chunk = chunkForBlock(content, target.blockNo);
        return {
          targetId: args.targetId,
          blockNo: target.blockNo,
          offsetUtf16: 0,
          chunkNo: chunk.chunkNo,
          isMain: chunk.isMain,
          sourceKey: chunk.sourceKey,
          occurrence: 0,
          fragment: "mock",
        };
      }
      case "save_position": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        const book = state.books.find((item) => item.id === session.bookId);
        const locator = args.locator;
        if (!book || !locator || locator.revision !== session.revision) return fail("STALE_SESSION");
        if (args.sequence <= session.lastSeq) {
          const old = state.positions[session.bookId];
          return {
            acceptedSequence: session.lastSeq,
            accepted: false,
            progress: old ? old.progress : 0,
            chapterTitle: old ? old.chapterTitle : null,
            updatedAt: now(),
          };
        }
        session.lastSeq = args.sequence;
        const content = contentFor(session.bookId);
        const chunk = chunkForBlock(content, locator.blockNo);
        const idx = chunk.blocks.findIndex((block) => block.no === locator.blockNo);
        const before = chunk.blocks.slice(0, idx).reduce((sum, block) => sum + units(block), 0);
        const progress =
          content.totalUnits > 0
            ? Math.max(0, Math.min(1, (chunk.mainStart + before + locator.offsetUtf16) / content.totalUnits))
            : 0;
        const chapterTitle = chapterFor(content, locator.blockNo);
        const stored = { ...locator, progress };
        state.positions[session.bookId] = { locator: stored, progress, chapterTitle, updatedAt: now() };
        return {
          acceptedSequence: args.sequence,
          accepted: true,
          progress,
          chapterTitle,
          updatedAt: now(),
        };
      }
      case "close_book": {
        const session = state.sessions.get(args.sessionId);
        if (!session) return fail("STALE_SESSION");
        if (args.finalPosition) {
          // The real Rust close_book saves the final anchor before removing
          // the session; the mock must do the same or resume tests lie.
          await invoke("save_position", {
            sessionId: args.sessionId,
            sequence: session.lastSeq + 1,
            locator: args.finalPosition,
          });
        }
        state.sessions.delete(args.sessionId);
        return null;
      }
      case "get_image": {
        if (!state.sessions.has(args.sessionId)) return fail("STALE_SESSION");
        if (args.resourceId !== "img-ok") return fail("RESOURCE_UNAVAILABLE");
        return await (await fetch("/__mock_image.png")).arrayBuffer();
      }
      case "bind_image": {
        if (!state.sessions.has(args.sessionId)) return fail("STALE_SESSION");
        return { resourceId: args.resourceId, width: 120, height: 120, mime: "image/png" };
      }
      case "remove_book": {
        state.books = state.books.filter((book) => book.id !== args.bookId);
        delete state.positions[args.bookId];
        for (const [sid, session] of state.sessions) if (session.bookId === args.bookId) state.sessions.delete(sid);
        return null;
      }
      case "start_import": {
        const jobId = `mock-job-${++importJobCounter}`;
        const job = {
          jobId,
          kind: "import",
          snapshot: {
            jobId,
            eventNo: 1,
            phase: "picking",
            completed: 0,
            total: null,
            unit: "bytes",
            bookId: null,
            error: null,
            format: null,
            encoding: null,
            encodingCandidates: [],
            formatChoices: [],
            displayName: null,
            title: null,
            warnings: [],
          },
        };
        state.jobs.set(jobId, job);
        setTimeout(() => {
          if (job.snapshot.phase === "picking") {
            bump(job, (s) => {
              s.phase = "copying";
              s.displayName = "山城旧事.txt";
            });
          }
        }, 260);
        setTimeout(() => {
          if (job.snapshot.phase === "copying") {
            bump(job, (s) => {
              s.phase = "checking";
              s.unit = "bytes";
              s.total = 362880;
            });
          }
        }, 650);
        setTimeout(() => {
          if (job.snapshot.phase === "checking") {
            bump(job, (s) => {
              s.phase = "preview";
              s.format = "txt";
              s.encoding = "gb18030";
              s.encodingCandidates = ["gb18030", "gbk", "big5", "utf-8"];
              s.formatChoices = ["txt"];
              s.total = null;
              s.completed = 0;
            });
          }
        }, 980);
        return snapshot(job);
      }
      case "get_import": {
        const job = state.jobs.get(args.jobId);
        if (!job) return fail("NOT_FOUND");
        return snapshot(job);
      }
      case "cancel_import": {
        const job = state.jobs.get(args.jobId);
        if (!job) return fail("NOT_FOUND");
        if (!["ready", "existing", "cancelled", "failed", "committing"].includes(job.snapshot.phase)) {
          bump(job, (s) => {
            s.phase = "cancelled";
            s.total = null;
            s.completed = 0;
          });
        }
        return snapshot(job);
      }
      case "preview_text": {
        const job = state.jobs.get(args.jobId);
        if (!job) return fail("NOT_FOUND");
        const enc = args.encoding;
        return {
          encoding: enc,
          candidates: job.snapshot.encodingCandidates,
          snippets: [
            { label: "开头", text: encodings[enc] || encodings["utf-8"] },
            { label: "中段", text: (encodings[enc] || "").split("\n\n")[1] || "" },
          ],
          formatChoices: job.snapshot.formatChoices,
          note: "仅显示开头与中段片段，确认后会完整解码。",
        };
      }
      case "confirm_text": {
        const job = state.jobs.get(args.jobId);
        if (!job) return fail("NOT_FOUND");
        bump(job, (s) => {
          s.phase = "indexing";
          s.format = args.format;
          s.encoding = args.encoding;
          s.unit = "steps";
          s.total = 3;
          s.completed = 0;
        });
        setTimeout(() => {
          if (job.snapshot.phase === "indexing") bump(job, (s) => (s.completed = 1));
        }, 380);
        setTimeout(() => {
          if (job.snapshot.phase === "indexing") {
            bump(job, (s) => {
              s.phase = "committing";
              s.completed = 2;
            });
          }
        }, 720);
        setTimeout(() => {
          if (job.snapshot.phase === "committing") {
            const newId = "imported-txt";
            if (!state.books.some((book) => book.id === newId)) {
              state.books.unshift({
                id: newId,
                format: "txt",
                title: "山城旧事",
                author: null,
                encoding: "gb18030",
                sizeBytes: 362880,
                revision: 1,
                importedAt: now(),
                lastOpenedAt: null,
                hasCover: false,
                hasProgress: false,
                progress: 0,
                chapterTitle: null,
              });
              state.contents[newId] = buildSimple("山城旧事", null, "txt", ["第一章 山城旧事", "第二章 江边"]);
            }
            bump(job, (s) => {
              s.phase = "ready";
              s.bookId = newId;
              s.title = "山城旧事";
              s.unit = "steps";
              s.total = 3;
              s.completed = 3;
            });
          }
        }, 1080);
        return snapshot(job);
      }
      case "redecode_book": {
        const book = state.books.find((item) => item.id === args.bookId);
        if (!book) return fail("NOT_FOUND");
        const jobId = `mock-redecode-${++state.redecodeCount}`;
        const job = {
          jobId,
          kind: "redecode",
          bookId: book.id,
          snapshot: {
            jobId,
            eventNo: 1,
            phase: "preview",
            completed: 0,
            total: null,
            unit: "bytes",
            bookId: null,
            error: null,
            format: book.format,
            encoding: book.encoding || "utf-8",
            encodingCandidates: ["utf-8", "gb18030", "gbk", "big5"],
            formatChoices: [book.format],
            displayName: book.title,
            title: book.title,
            warnings: [],
          },
        };
        state.jobs.set(jobId, job);
        return snapshot(job);
      }
      default:
        return fail("INVALID_INPUT", "mock command not implemented: " + cmd);
    }
  }

  window.__TAURI__ = {
    core: { invoke: (cmd, args) => Promise.resolve().then(() => invoke(cmd, args)) },
    event: { listen: async () => () => {} },
  };
})();
