use std::path::{Path, PathBuf};
use tauri::{webview::DownloadEvent, Runtime, Webview};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileSaveDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, FOS_DONTADDTORECENT,
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    SIGDN_FILESYSPATH,
};

pub const INITIALIZATION_SCRIPT: &str =
    "Object.defineProperty(window, '__DEEPTUTOR_NATIVE_DOWNLOADS__', { value: true });";

pub fn handle_download<R: Runtime>(
    webview: Webview<R>,
    event: DownloadEvent<'_>,
    export_dir: &Path,
) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            notify(&webview, url.as_str(), "choosing", None, None);
            match choose_destination(&webview, destination, export_dir) {
                Ok(Some(path)) => {
                    *destination = path;
                    true
                }
                Ok(None) => {
                    notify(&webview, url.as_str(), "cancelled", None, None);
                    false
                }
                Err(error) => {
                    tracing::warn!(%error, "无法选择导出文件位置");
                    notify(&webview, url.as_str(), "failed", None, Some(&error));
                    false
                }
            }
        }
        DownloadEvent::Finished { url, path, success } => {
            if success && path.as_ref().is_some_and(|path| path.is_file()) {
                notify(&webview, url.as_str(), "saved", path.as_deref(), None);
            } else {
                notify(
                    &webview,
                    url.as_str(),
                    "failed",
                    None,
                    Some("文件未能保存，请检查目标目录是否可写、磁盘空间是否足够，然后重试。"),
                );
            }
            true
        }
        _ => true,
    }
}

fn notify<R: Runtime>(
    webview: &Webview<R>,
    url: &str,
    status: &str,
    path: Option<&Path>,
    error: Option<&str>,
) {
    let detail = serde_json::json!({
        "url": url,
        "status": status,
        "path": path.map(|path| path.to_string_lossy()),
        "error": error,
    });
    if let Err(error) = webview.eval(format!(
        "window.dispatchEvent(new CustomEvent('deeptutor:download', {{ detail: {detail} }}));"
    )) {
        tracing::warn!(%error, "无法通知界面导出结果");
    }
}

fn choose_destination<R: Runtime>(
    webview: &Webview<R>,
    suggested: &Path,
    export_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    std::fs::create_dir_all(export_dir)
        .map_err(|error| format!("无法创建默认导出目录：{error}"))?;
    let owner = webview
        .window()
        .hwnd()
        .map_err(|error| format!("无法获取导出窗口：{error}"))?;
    let filename = HSTRING::from(
        suggested
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("笔记.md")),
    );
    let extension = suggested
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("md");
    let filter_name = HSTRING::from(match extension {
        "md" => "Markdown 文档",
        "docx" => "Word 文档",
        _ => "导出文件",
    });
    let pattern = HSTRING::from(format!("*.{extension}"));

    // WebView 下载回调在窗口线程运行；配对初始化，兼容已初始化的 STA 线程。
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|error| format!("无法初始化另存为窗口：{error}"))?;
    }
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    let _com = ComGuard;
    let result = (|| -> windows::core::Result<Option<PathBuf>> {
        unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(w!("导出笔记 — 另存为"))?;
            dialog.SetOptions(
                FOS_FORCEFILESYSTEM
                    | FOS_OVERWRITEPROMPT
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR
                    | FOS_DONTADDTORECENT,
            )?;
            dialog.SetFileName(&filename)?;
            dialog.SetDefaultExtension(&HSTRING::from(extension))?;
            dialog.SetFileTypes(&[
                COMDLG_FILTERSPEC {
                    pszName: windows::core::PCWSTR(filter_name.as_ptr()),
                    pszSpec: windows::core::PCWSTR(pattern.as_ptr()),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ])?;
            let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(export_dir), None)?;
            dialog.SetFolder(&folder)?;
            if let Err(error) = dialog.Show(Some(owner)) {
                if error.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(error);
            }
            let selected = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            // Shell 返回的路径由 COM 分配，即使转换失败也必须释放。
            let path = selected.to_string();
            CoTaskMemFree(Some(selected.as_ptr().cast()));
            Ok(Some(PathBuf::from(path?)))
        }
    })();
    result.map_err(|error| format!("无法打开另存为窗口：{error}"))
}
