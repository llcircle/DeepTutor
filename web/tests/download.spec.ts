import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { downloadBlob, safeDownloadFilename } from "@/lib/download";

describe("笔记导出下载", () => {
  const createObjectURL = vi.fn(() => "blob:note-export");
  const revokeObjectURL = vi.fn();

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("URL", { createObjectURL, revokeObjectURL });
  });

  afterEach(() => {
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("将下载链接加入文档后触发，并延迟释放文件内容", async () => {
    const blob = new Blob(["# 复习笔记"], { type: "text/markdown;charset=utf-8" });
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(function (this: HTMLAnchorElement) {
        expect(this.isConnected).toBe(true);
        expect(this.download).toBe("复习笔记.md");
        expect(this.getAttribute("href")).toBe("blob:note-export");
      });

    await expect(downloadBlob(blob, "复习笔记.md")).resolves.toEqual({
      status: "started",
    });
    expect(createObjectURL).toHaveBeenCalledWith(blob);
    expect(click).toHaveBeenCalledOnce();
    expect(document.querySelector('a[download]')).toBeNull();
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(59_999);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:note-export");
  });

  it("触发下载失败时仍清理链接和对象 URL", async () => {
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {
      throw new Error("下载通道不可用");
    });
    await expect(downloadBlob(new Blob(["笔记"]), "笔记.md")).rejects.toThrow(
      "下载通道不可用",
    );
    expect(document.querySelector('a[download]')).toBeNull();
    vi.runOnlyPendingTimers();
    expect(revokeObjectURL).toHaveBeenCalledOnce();
  });
});

describe("桌面原生另存为", () => {
  const createObjectURL = vi.fn(() => "blob:desktop-export");
  const revokeObjectURL = vi.fn();
  const result = (detail: Record<string, unknown>) =>
    window.dispatchEvent(
      new CustomEvent("deeptutor:download", {
        detail: { url: "blob:desktop-export", ...detail },
      }),
    );

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("URL", { createObjectURL, revokeObjectURL });
    Object.defineProperty(window, "__DEEPTUTOR_NATIVE_DOWNLOADS__", {
      configurable: true,
      value: true,
    });
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  });

  afterEach(() => {
    Reflect.deleteProperty(window, "__DEEPTUTOR_NATIVE_DOWNLOADS__");
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("等待文件实际保存，忽略其他下载，并允许用户长时间选择位置", async () => {
    const saved = vi.fn();
    const pending = downloadBlob(new Blob(["中文笔记"]), "中文笔记.md");
    void pending.then(saved);
    result({ url: "blob:another", status: "saved", path: "D:\\other.md" });
    await Promise.resolve();
    expect(saved).not.toHaveBeenCalled();
    result({ status: "choosing" });
    vi.advanceTimersByTime(180_000);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    result({ status: "saved", path: "D:\\外部资料\\中文笔记.md" });
    await expect(pending).resolves.toEqual({
      status: "saved",
      path: "D:\\外部资料\\中文笔记.md",
    });
    expect(document.querySelector('a[download]')).toBeNull();
    expect(revokeObjectURL).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("取消另存为会结束等待并释放文件内容", async () => {
    const pending = downloadBlob(new Blob(["笔记"]), "笔记.md");
    result({ status: "cancelled" });
    // WebView 随后上报取消下载，不应把用户取消变成错误。
    result({ status: "failed", error: "下载已取消" });
    await expect(pending).resolves.toEqual({ status: "cancelled" });
    expect(revokeObjectURL).toHaveBeenCalledOnce();
  });

  it("保存失败会反馈真实错误并清理监听器", async () => {
    const remove = vi.spyOn(window, "removeEventListener");
    const pending = downloadBlob(new Blob(["笔记"]), "笔记.docx");
    const assertion = expect(pending).rejects.toThrow("目标目录只读");
    result({ status: "failed", error: "目标目录只读" });
    await assertion;
    expect(remove).toHaveBeenCalledWith("deeptutor:download", expect.any(Function));
    expect(revokeObjectURL).toHaveBeenCalledOnce();
  });

  it("原生通道未启动时报告错误而不假报成功", async () => {
    const pending = downloadBlob(new Blob(["笔记"]), "笔记.md");
    const assertion = expect(pending).rejects.toThrow("另存为窗口未能打开");
    vi.advanceTimersByTime(60_000);
    await assertion;
    expect(revokeObjectURL).toHaveBeenCalledOnce();
  });

  it("触发下载时异常也能清理原生监听器和超时计时器", async () => {
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {
      throw new Error("下载通道不可用");
    });
    await expect(downloadBlob(new Blob(["笔记"]), "笔记.md")).rejects.toThrow(
      "下载通道不可用",
    );
    expect(vi.getTimerCount()).toBe(0);
    expect(revokeObjectURL).toHaveBeenCalledOnce();
  });
});

describe("Windows 导出文件名", () => {
  it.each([
    ['复习/笔记:第*一?章"<标题>|', "复习笔记第一章标题"],
    ["  中文   笔记.  ", "中文 笔记"],
    ["CON", "_CON"],
    ["aux.txt", "_aux.txt"],
    ["LPT9", "_LPT9"],
    ["..", "notebook"],
    ["", "notebook"],
  ])("清理 %s", (title, expected) => {
    expect(safeDownloadFilename(title, "notebook")).toBe(expected);
  });

  it("截短后仍不保留结尾的句点和空格", () => {
    expect(safeDownloadFilename(`${"笔".repeat(119)}.更多`)).toBe("笔".repeat(119));
  });
});
