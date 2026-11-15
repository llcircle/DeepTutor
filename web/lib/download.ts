/**
 * 通过浏览器/Tauri WebView 的下载通道保存 Blob。
 *
 * 不能在 click 后立即释放 object URL：WebView2 可能尚未开始读取，
 * 这样会表现为界面提示成功但外部没有文件。
 */
export function downloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.style.display = "none";
  document.body.appendChild(anchor);
  try {
    anchor.click();
  } finally {
    anchor.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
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
