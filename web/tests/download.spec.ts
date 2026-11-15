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

  it("将下载链接加入文档后触发，并延迟释放文件内容", () => {
    const blob = new Blob(["# 复习笔记"], { type: "text/markdown;charset=utf-8" });
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(function (this: HTMLAnchorElement) {
        expect(this.isConnected).toBe(true);
        expect(this.download).toBe("复习笔记.md");
        expect(this.getAttribute("href")).toBe("blob:note-export");
      });

    downloadBlob(blob, "复习笔记.md");
    expect(createObjectURL).toHaveBeenCalledWith(blob);
    expect(click).toHaveBeenCalledOnce();
    expect(document.querySelector('a[download]')).toBeNull();
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(59_999);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:note-export");
  });

  it("触发下载失败时仍清理链接和对象 URL", () => {
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {
      throw new Error("下载通道不可用");
    });
    expect(() => downloadBlob(new Blob(["笔记"]), "笔记.md")).toThrow(
      "下载通道不可用",
    );
    expect(document.querySelector('a[download]')).toBeNull();
    vi.runOnlyPendingTimers();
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
