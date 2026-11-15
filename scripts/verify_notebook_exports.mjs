import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

// --prepare 启动隔离 EXE 并创建夹具；通过真实桌面另存为后运行 --verify。
const project = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const output = path.join(project, "artifacts/notebook-export-verification");
const manifestPath = path.join(output, "desktop-fixture.json");
const require = createRequire(path.join(project, "web/package.json"));
const { unzipSync, strFromU8 } = require("fflate");
const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const originalDatabase = path.join(project, "artifacts/portable/DeepTutor/data/deeptutor.sqlite3");

async function api(serviceUrl, endpoint, body) {
  const response = await fetch(`${serviceUrl}/api${endpoint}`, {
    method: body === undefined ? "GET" : "POST",
    signal: AbortSignal.timeout(30000),
    ...(body === undefined ? {} : {
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    }),
  });
  assert(response.ok, `${endpoint}：HTTP ${response.status}`);
  return response.json();
}

await mkdir(output, { recursive: true });
if (process.argv.includes("--prepare")) {
  const root = path.join(output, `desktop-${Date.now()}`);
  const external = path.join(output, `外部导出-${Date.now()}`);
  await cp(path.join(project, "artifacts/portable-package/DeepTutor"), root, { recursive: true });
  await mkdir(external);
  const child = spawn(path.join(root, "DeepTutor.exe"), [], {
    cwd: root, detached: true, windowsHide: true, stdio: "ignore",
    env: { ...process.env, DEEPTUTOR_PORTABLE_ROOT: root, RUST_LOG: "deeptutor_desktop_lib=info,tauri=warn" },
  });
  let launchError;
  child.on("error", error => { launchError = error; });
  try {
    let serviceUrl;
    for (let attempt = 0; attempt < 160; attempt++) {
      if (launchError) throw launchError;
      assert.equal(child.exitCode, null, "隔离 EXE 提前退出");
      const log = await readFile(path.join(root, "logs/desktop.log"), "utf8").catch(() => "");
      serviceUrl = [...log.matchAll(/(?:^|\s)url=(http:\/\/127\.0\.0\.1:\d+)/g)].at(-1)?.[1];
      if (serviceUrl) {
        const healthy = await fetch(`${serviceUrl}/health`, { signal: AbortSignal.timeout(1000) })
          .then(response => response.ok).catch(() => false);
        if (healthy) break;
      }
      await delay(250);
    }
    assert(serviceUrl, "最终 EXE 启动超时");
    const content = "# 中文笔记导出验收\n\n" +
      "公式：$E=mc^2$，反斜杠：\\alpha。\n\n```python\nprint('你好')\n```\n\n" +
      "[来源链接](https://example.org/source)\n\n尾部标记：NOTE_EXPORT_END";
    const note = await api(serviceUrl, "/documents", { title: "中文笔记导出验收", content });
    const { notebook } = await api(serviceUrl, "/notebooks", {
      name: "收藏导出验收", description: "验证整个收藏夹的完整导出",
    });
    for (const [index, title] of ["第一条中文笔记", "第二条公式笔记"].entries()) {
      await api(serviceUrl, "/notebooks/actions/add-record", {
        notebook_ids: [notebook.id], record_type: "chat", title,
        summary: `第 ${index + 1} 条摘要`, output: `${content}\n\n收藏尾部：${index + 1}`,
      });
    }
    const fixture = {
      pid: child.pid, root, external, serviceUrl, noteId: note.id, notebookId: notebook.id,
      binarySha256: sha(await readFile(path.join(root, "DeepTutor.exe"))),
      originalDatabaseSha256: await readFile(originalDatabase).then(sha).catch(() => null),
      markdownPath: path.join(external, "中文笔记.md"),
      wordPath: path.join(external, "中文笔记.docx"),
      favoritesPath: path.join(external, "收藏笔记.md"),
    };
    await writeFile(manifestPath, JSON.stringify(fixture, null, 2) + "\n", "utf8");
    child.unref();
    console.log(JSON.stringify(fixture, null, 2));
  } catch (error) {
    child.kill();
    throw error;
  }
} else if (process.argv.includes("--verify")) {
  const fixture = JSON.parse(await readFile(manifestPath, "utf8"));
  const note = await api(fixture.serviceUrl, `/documents/${fixture.noteId}`);
  const markdown = await readFile(fixture.markdownPath, "utf8");
  assert.equal(markdown, note.content, "另存为的 Markdown 与最新笔记内容不一致");
  assert(markdown.includes("NOTE_EXPORT_END"), "笔记尾部丢失");
  assert(markdown.includes("print('你好')"), "代码内容丢失");
  assert(markdown.includes("$E=mc^2$"), "公式内容丢失");
  const word = await readFile(fixture.wordPath);
  const files = unzipSync(word);
  assert(files["[Content_Types].xml"] && files["word/document.xml"], "Word 文件无效");
  const xml = strFromU8(files["word/document.xml"]);
  for (const text of ["中文笔记导出验收", "NOTE_EXPORT_END", "你好", "E=mc^2"]) {
    assert(xml.includes(text), `Word 缺少内容：${text}`);
  }
  const expectedResponse = await fetch(
    `${fixture.serviceUrl}/api/notebooks/${fixture.notebookId}/export`,
    { signal: AbortSignal.timeout(30000) },
  );
  assert(expectedResponse.ok, "无法读取收藏导出正文");
  const favorites = await readFile(fixture.favoritesPath, "utf8");
  assert.equal(favorites, await expectedResponse.text(), "收藏导出内容不完整");
  assert(favorites.includes("第一条中文笔记") && favorites.includes("第二条公式笔记"));
  if (fixture.originalDatabaseSha256) {
    assert.equal(sha(await readFile(originalDatabase)), fixture.originalDatabaseSha256,
      "验收不应修改正式用户数据库");
  }
  const report = {
    passed: true, binarySha256: fixture.binarySha256,
    checks: [
      "最终 EXE 的笔记 Markdown 导出到应用目录之外，逐字匹配最新已保存正文",
      "最终 EXE 的 Word 导出为有效 DOCX，包含中文、代码、公式和尾部标记",
      "收藏夹的两条完整笔记及摘要均导出，逐字匹配 Rust 导出接口",
      "正式用户数据库哈希保持一致",
    ],
    files: await Promise.all(
      [fixture.markdownPath, fixture.wordPath, fixture.favoritesPath].map(async file => {
        const bytes = await readFile(file);
        return { path: file, bytes: bytes.length, sha256: sha(bytes) };
      }),
    ),
  };
  await writeFile(path.join(output, "desktop-export-report.json"),
    JSON.stringify(report, null, 2) + "\n", "utf8");
  console.log(JSON.stringify(report, null, 2));
} else {
  throw new Error("请使用 --prepare 创建桌面验收夹具，另存为完成后使用 --verify 校验文件。");
}
