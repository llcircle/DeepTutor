import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

// 使用干净发行载荷和隔离数据库；浏览器回归验证最终静态资源，另保留真实 EXE 供界面验收。
const project = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const output = path.join(project, "artifacts/note-markdown-verification");
const fixturePath = path.join(output, "desktop-fixture.json");
const require = createRequire(path.join(project, "web/package.json"));
const { chromium } = require("@playwright/test");
const formulaList = blocks => {
  const result = [];
  const walk = value => {
    if (!value || typeof value !== "object") return;
    if (["math", "inlineMath"].includes(value.type)) result.push(value.props.formula);
    Object.values(value).forEach(child => {
      if (Array.isArray(child)) child.forEach(walk);
      else if (child && typeof child === "object") walk(child);
    });
  };
  walk(blocks);
  return result;
};
await mkdir(output, { recursive: true });
async function request(serviceUrl, endpoint, body) {
  const response = await fetch(`${serviceUrl}/api${endpoint}`, {
    method: body === undefined ? "GET" : "POST",
    signal: AbortSignal.timeout(30000),
    ...(body === undefined ? {} : {
      headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    }),
  });
  assert(response.ok, `${endpoint}：HTTP ${response.status}`);
  return response.json();
}
async function until(check, label) {
  for (let attempt = 0; attempt < 100; attempt++) {
    const result = await check();
    if (result) return result;
    await delay(200);
  }
  throw new Error(`等待超时：${label}`);
}

if (process.argv.includes("--prepare")) {
  const root = path.join(output, `desktop-${Date.now()}`);
  await cp(path.join(project, "artifacts/portable-package/DeepTutor"), root, { recursive: true });
  const child = spawn(path.join(root, "DeepTutor.exe"), [], {
    cwd: root, detached: true, windowsHide: true, stdio: "ignore",
    env: { ...process.env, DEEPTUTOR_PORTABLE_ROOT: root, RUST_LOG: "deeptutor_desktop_lib=info,tauri=warn" },
  });
  let launchError;
  child.on("error", error => { launchError = error; });
  let browser;
  try {
    const serviceUrl = await until(async () => {
      if (launchError) throw launchError;
      assert.equal(child.exitCode, null, "验收 EXE 提前退出");
      const log = await readFile(path.join(root, "logs/desktop.log"), "utf8").catch(() => "");
      const url = [...log.matchAll(/(?:^|\s)url=(http:\/\/127\.0\.0\.1:\d+)/g)].at(-1)?.[1];
      return url && await fetch(`${url}/health`).then(r => r.ok).catch(() => false) ? url : null;
    }, "隔离 EXE 启动");
    const source = String.raw`# Markdown 渲染验收

**粗体**、*斜体*、~~删除线~~，行内公式 $\sigma_{x_i}=s\sqrt{d_{ii}}$。

反斜杠公式 \(x_i=\frac{a}{b}\)。

| 类型 | 公式 |
| --- | --- |
| 标准差 | $\sigma_{x_i}=s\sqrt{d_{ii}}$ |
| 绝对值 | $\left|x_1\right|$ |

\[
A=\begin{bmatrix}a&b\\c&d\end{bmatrix}
\]

$$\sum_{i=1}^{n}
x_i$$

- 父级 $x_1$
  - 子级 $y_2$

- [x] 已完成
- [ ] 待完成

` + '```rust\nfn main() { println!("$a_i$"); }\n```' + "\n\n笔记尾部：MARKDOWN_END";
    const fresh = await request(serviceUrl, "/documents", { title: "Markdown 渲染验收", content: source });
    const legacyBlocks = [{
      id: "legacy-table", type: "table", props: {}, content: {
        type: "tableContent", columnWidths: [180, 420], headerRows: 1,
        rows: [
          { cells: [
            { type: "tableCell", props: {}, content: [{ type: "text", text: "名称", styles: {} }] },
            { type: "tableCell", props: {}, content: [{ type: "text", text: "公式", styles: {} }] },
          ] },
          { cells: [
            { type: "tableCell", props: {}, content: [{ type: "text", text: "旧公式", styles: { bold: true } }] },
            { type: "tableCell", props: { textAlignment: "right" }, content: [
              { type: "text", text: "$\\sigma", styles: {} },
              { type: "text", text: "{x", styles: { italic: true } },
              { type: "text", text: "i}=s\\sqrt{d_{ii}}$", styles: {} },
            ] },
          ] },
        ],
      },
    }, { id: "legacy-tail", type: "paragraph", props: {}, content: [
      { type: "text", text: "旧笔记尾部保持原样", styles: {} },
    ] }];
    const legacy = await request(serviceUrl, "/documents", {
      title: "旧笔记公式兼容验收", blocks: legacyBlocks,
    });
    browser = await chromium.launch({ channel: "msedge", headless: true });
    const page = await browser.newPage({ viewport: { width: 1440, height: 1080 } });
    const pageErrors = [];
    page.on("pageerror", error => pageErrors.push(error.message));
    await page.goto(`${serviceUrl}/co-writer/${fresh.id}`, { waitUntil: "domcontentloaded" });
    await page.locator(".dt-note-editor .katex").first().waitFor();
    const saved = await until(async () => {
      const note = await request(serviceUrl, `/documents/${fresh.id}`);
      return note.blocks && formulaList(note.blocks).length === 8 ? note : null;
    }, "新笔记解析、显示与自动保存");
    assert.equal(await page.locator(".dt-note-editor .katex").count(), 8);
    assert.equal(await page.locator(".dt-note-editor table .katex").count(), 2);
    assert.equal(await page.locator(".dt-note-editor .katex-error").count(), 0);
    assert.equal(await page.locator('[data-content-type="checkListItem"]').count(), 2);
    assert.equal(await page.locator('[data-content-type="codeBlock"]').count(), 1);
    assert(!JSON.stringify(saved.blocks).includes("DTNOTE"), "临时占位符泄漏到持久化内容");
    assert(saved.content.includes("MARKDOWN_END") && saved.content.includes('println!("$a_i$")'));
    assert(saved.content.includes("$\\sigma_{x_i}=s\\sqrt{d_{ii}}$"));
    await page.screenshot({ path: path.join(output, "markdown-rendered.png"), fullPage: true });

    await page.locator('[data-content-type="paragraph"] .bn-inline-content').last().click();
    await page.keyboard.press("Control+End");
    const pasted = String.raw`粘贴公式 $P_i=\frac{a_b}{c_d}$`;
    await page.locator('.bn-editor[contenteditable="true"]').evaluate((element, text) => {
      const clipboardData = new DataTransfer();
      clipboardData.setData("text/plain", text);
      clipboardData.setData("text/html", "<p>应优先读取 Markdown 源码</p>");
      element.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
    }, pasted);
    const afterPaste = await until(async () => {
      const note = await request(serviceUrl, `/documents/${fresh.id}`);
      return formulaList(note.blocks).includes(String.raw`P_i=\frac{a_b}{c_d}`) ? note : null;
    }, "粘贴公式保存");
    assert.equal(formulaList(afterPaste.blocks).length, 9, "粘贴不应替换原有公式");
    await until(async () => await page.locator(".dt-note-editor .katex").count() === 9,
      "粘贴后显示第 9 处公式");
    assert(!JSON.stringify(afterPaste.blocks).includes("DTNOTE"));
    await page.reload({ waitUntil: "domcontentloaded" });
    await until(async () => await page.locator(".dt-note-editor .katex").count() === 9,
      "刷新后重建公式节点");
    const markdown = await fetch(`${serviceUrl}/api/documents/${fresh.id}/markdown`).then(r => r.text());
    assert.equal(markdown, afterPaste.content, "导出正文与最新笔记不一致");

    await page.goto(`${serviceUrl}/co-writer/${legacy.id}`, { waitUntil: "domcontentloaded" });
    await page.locator(".dt-note-editor table .katex").waitFor();
    const upgraded = await until(async () => {
      const note = await request(serviceUrl, `/documents/${legacy.id}`);
      return note.revision > legacy.revision ? note : null;
    }, "旧笔记局部升级保存");
    assert.deepEqual(formulaList(upgraded.blocks), [String.raw`\sigma_{x_i}=s\sqrt{d_{ii}}`]);
    assert.deepEqual(upgraded.blocks.map(block => block.id), ["legacy-table", "legacy-tail"]);
    assert.deepEqual(upgraded.blocks[0].content.columnWidths, [180, 420]);
    assert.equal(upgraded.blocks[0].content.rows[1].cells[1].props.textAlignment, "right");
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.locator(".dt-note-editor table .katex").waitFor();
    await delay(1200);
    assert.equal((await request(serviceUrl, `/documents/${legacy.id}`)).revision, upgraded.revision,
      "重复打开不应反复迁移或触发保存");
    assert.deepEqual(pageErrors, [], "页面发生 JavaScript 错误");
    const fixture = { root, pid: child.pid, serviceUrl, freshId: fresh.id, legacyId: legacy.id };
    await writeFile(fixturePath, JSON.stringify(fixture, null, 2) + "\n", "utf8");
    await writeFile(path.join(output, "browser-report.json"), JSON.stringify({
      passed: true, time: new Date().toISOString(),
      binarySha256: createHash("sha256").update(await readFile(path.join(root, "DeepTutor.exe"))).digest("hex"),
      checks: [
        "最终便携资源通过真实 EXE 启动的 Rust 服务加载，无页面脚本异常",
        "表格、下划标、反斜杠、多行公式共 8 处 KaTeX，代码、嵌套列表和任务列表完整",
        "真实编辑器粘贴经过专用解析并保存第 9 处公式，刷新后仍可显示",
        "旧笔记表格局部修复，块编号、列宽与对齐保持，重复打开不反复保存",
        "Markdown 导出逐字匹配最新正文，临时占位符未进入数据库",
      ],
    }, null, 2) + "\n", "utf8");
    console.log(JSON.stringify({ passed: true, ...fixture }, null, 2));
    child.unref();
  } catch (error) {
    child.kill();
    throw error;
  } finally {
    await browser?.close();
  }
} else if (process.argv.includes("--stop")) {
  const fixture = JSON.parse(await readFile(fixturePath, "utf8"));
  const { stdout } = await import("node:child_process").then(({ execFile }) =>
    new Promise((resolve, reject) => execFile("powershell.exe", ["-NoProfile", "-Command",
      `Get-Process -Id ${Number(fixture.pid)} -ErrorAction Stop | Select-Object -ExpandProperty Path`,
    ], (error, stdout) => error ? reject(error) : resolve({ stdout }))));
  assert.equal(path.resolve(stdout.trim()).toLowerCase(),
    path.join(fixture.root, "DeepTutor.exe").toLowerCase(), "拒绝终止其他进程");
  process.kill(fixture.pid);
  console.log("已关闭本轮隔离 EXE。");
} else {
  throw new Error("请使用 --prepare 运行回归并启动隔离桌面，界面验收结束后使用 --stop。");
}
