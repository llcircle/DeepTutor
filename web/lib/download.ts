export type DownloadResult =
  | { status: "saved"; path: string }
  | { status: "cancelled" | "started" };

interface NativeDownloadEvent {
  url: string;
  status: "choosing" | "saved" | "cancelled" | "failed";
  path?: string;
  error?: string;
}

/** 桌面版等待原生另存为结果，浏览器版使用常规下载通道。 */
export async function downloadBlob(
  blob: Blob,
  filename: string,
): Promise<DownloadResult> {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.style.display = "none";
  document.body.appendChild(anchor);
  const native = (
    window as Window & { __DEEPTUTOR_NATIVE_DOWNLOADS__?: boolean }
  ).__DEEPTUTOR_NATIVE_DOWNLOADS__;
  let cleanup = () => {};
  try {
    if (native) {
      return await new Promise<DownloadResult>((resolve, reject) => {
        const timeout = setTimeout(
          () => reject(new Error("另存为窗口未能打开，请重试导出。")),
          60_000,
        );
        const onResult = (event: Event) => {
          const result = (event as CustomEvent<NativeDownloadEvent>).detail;
          if (result?.url !== url) return;
          clearTimeout(timeout);
          if (result.status === "saved" && result.path) {
            resolve({ status: "saved", path: result.path });
          } else if (result.status === "cancelled") {
            resolve({ status: "cancelled" });
          } else if (result.status === "failed") {
            reject(new Error(result.error || "文件保存失败，请重试。"));
          }
        };
        cleanup = () => {
          clearTimeout(timeout);
          window.removeEventListener("deeptutor:download", onResult);
        };
        window.addEventListener("deeptutor:download", onResult);
        anchor.click();
      });
    }
    anchor.click();
    return { status: "started" };
  } finally {
    cleanup();
    anchor.remove();
    // 原生事件确认下载结束后即可释放；浏览器必须等待下载取得 Blob。
    if (native) URL.revokeObjectURL(url);
    else setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}

/** 过滤 Windows 下载文件名中的路径和控制字符。 */
export function safeDownloadFilename(
  value: string,
  fallback = "download",
): string {
  const cleaned = value
    .replace(/[\\/:*?"<>|]/g, "")
    .replace(/[\u0000-\u001f]/g, "")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 120)
    .replace(/[. ]+$/g, "");
  if (/^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(cleaned)) {
    return `_${cleaned}`;
  }
  return cleaned || fallback;
}
