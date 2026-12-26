//! Printing the current window's document, and exporting it as a PDF.
//!
//! Rendering adjustments for paper output (hiding the app chrome, fitting
//! Mermaid diagrams and images into an A4 page, etc.) live in the renderer's
//! `@media print` stylesheet (`frontend/style/print.css`). The renderer is
//! also switched to the light theme while the print dialog is open (see
//! `window.Arto.print` in `frontend/src/main.ts`) so printed output is
//! always light regardless of the UI theme.
//!
//! An export is the same print run into a file, for a reader at a screen
//! rather than for paper: one page as long as the document and as wide as its
//! text is set, in the reader's theme to the edges, which no choice in the
//! print dialog can do.
//!
//! It is still a print rather than `WKWebView`'s `createPDF`, which copies the
//! page as the window lays it out: the window would have to come apart in
//! front of the reader for the document to be copied whole, and what is taller
//! than a PDF page may be would be cut through the middle of a line.

#[cfg(target_os = "macos")]
use std::path::Path;

use arto_types::Location;

use dioxus::document;
#[cfg(target_os = "macos")]
use rust_i18n::t;

use super::task::spawn_detached;
#[cfg(target_os = "macos")]
use crate::keybindings::dispatcher::show_action_feedback;

/// Open the native print dialog for the current window's webview.
///
/// On macOS this runs an `NSPrintOperation`, so the system dialog provides
/// "Save as PDF" as well. `file` names the print job, which becomes
/// the default file name offered by "Save as PDF".
pub fn print_window(file: Option<Location>) {
    spawn_detached(async move {
        // Forcing the light theme for print (and restoring it afterwards)
        // only runs on macOS. There `run_print_dialog` awaits the print
        // sheet, so the light theme stays active until the content is
        // captured and can safely be restored once the sheet closes. On
        // other platforms `webview.print()` returns immediately with no
        // completion signal, so switching the theme would race the print
        // capture (restoring dark before the job is rendered); those
        // platforms rely on the print stylesheet instead, at the cost of
        // dark-baked Mermaid/code-block colors in the output.
        //
        // Either way the renderer has to draw what the reader never scrolled
        // to: diagrams, formulas and highlighting wait for the viewport, and
        // a print job has no viewport to wait for. Only the theme switch is
        // macOS-only; the drawing is not, and a page printed without it comes
        // out with blank diagram boxes and raw `$…$`.
        #[cfg(target_os = "macos")]
        let prepare = "window.Arto?.print?.prepare?.()";
        #[cfg(not(target_os = "macos"))]
        let prepare = "window.Arto?.print?.draw?.()";

        let mut eval = document::eval(&format!(
            r#"
            (async () => {{
                try {{
                    await {prepare};
                }} catch (e) {{
                    console.error("Print preparation failed:", e);
                }}
                dioxus.send(true);
            }})();
            "#
        ));
        let _ = eval.recv::<bool>().await;

        run_print_dialog(file).await;

        // Restore the theme that was active before printing.
        #[cfg(target_os = "macos")]
        let _ = document::eval("window.Arto?.print?.restore?.();");
    });
}

/// What `beginPdf` in `frontend/src/theme-switch.ts` says of the page.
#[cfg(target_os = "macos")]
#[derive(serde::Deserialize)]
struct PdfPage {
    /// The colour behind it, as red, green and blue.
    ground: [u8; 3],
    /// How wide its text is set, in CSS pixels.
    column: f64,
}

/// Ask where to, and write the document there as a PDF in the reader's theme.
#[cfg(target_os = "macos")]
pub fn export_pdf(file: Option<Location>) {
    spawn_detached(async move {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(pdf_name(job_title(file.as_ref())));
        let folder = file
            .as_ref()
            .and_then(crate::sources::local_path)
            .and_then(Path::parent);
        if let Some(parent) = folder {
            dialog = dialog.set_directory(parent);
        }
        let Some(destination) = dialog.save_file() else {
            return;
        };
        match write_pdf(file.as_ref(), &destination).await {
            Ok(()) => show_action_feedback(&t!("keybindings.feedback.pdf_saved")),
            Err(e) => {
                tracing::error!(%e, ?destination, "Failed to export a PDF");
                show_action_feedback(&t!("keybindings.feedback.pdf_not_saved"));
            }
        }
    });
}

/// The print dialog, whose printers include one that writes a PDF: printing
/// into a file is a call of each webview's own, and only WebKit's on macOS is
/// made here.
#[cfg(not(target_os = "macos"))]
pub fn export_pdf(file: Option<Location>) {
    print_window(file);
}

#[cfg(target_os = "macos")]
async fn write_pdf(file: Option<&Location>, destination: &Path) -> anyhow::Result<()> {
    use anyhow::{ensure, Context};

    let id = uuid::Uuid::new_v4();
    let end = format!("arto-pdf-end:{id}");
    let mut eval = document::eval(&format!(
        r#"
        (async () => {{
            try {{
                dioxus.send(await window.Arto.print.beginPdf("{end}"));
            }} catch (e) {{
                console.error("PDF preparation failed:", e);
                dioxus.send(null);
            }}
        }})();
        "#
    ));
    let page = eval.recv::<Option<PdfPage>>().await;
    let printed = std::env::temp_dir().join(format!("arto-{id}.pdf"));
    let success = match &page {
        Ok(Some(page)) => {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let export = macos::Export {
                file: &printed,
                column: page.column,
            };
            macos::start_print_operation(job_title(file), Some(export), tx);
            rx.await.unwrap_or(false)
        }
        _ => false,
    };
    let _ = document::eval("window.Arto?.print?.endPdf?.();");

    let pdf = std::fs::read(&printed);
    let _ = std::fs::remove_file(&printed);
    let page = page?.context("the page could not be prepared")?;
    ensure!(success, "the print operation did not finish");
    let pdf = super::pdf::finish(&pdf?, &end, page.ground, macos::MARGIN_PT as f32)?;
    std::fs::write(destination, pdf)?;
    Ok(())
}

/// What a print job is called, which is also the file name suggested for it.
#[cfg(target_os = "macos")]
fn job_title(file: Option<&Location>) -> Option<String> {
    let file = file?;
    match crate::sources::local_path(file) {
        Some(path) => Some(path.file_stem()?.to_string_lossy().into_owned()),
        None => crate::sources::name(file),
    }
}

/// The file name suggested for a job. A mounted document's name is a title,
/// which may hold a slash; a file name may not.
#[cfg(target_os = "macos")]
fn pdf_name(title: Option<String>) -> String {
    let title = title.unwrap_or_else(|| "Arto".to_string());
    format!("{}.pdf", title.replace('/', "-"))
}

/// Run the print dialog and resolve once it has been closed.
#[cfg(target_os = "macos")]
async fn run_print_dialog(file: Option<Location>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    macos::start_print_operation(job_title(file.as_ref()), None, tx);
    // Resolves when the dialog closes (delegate callback fires) or
    // immediately when the sender is dropped on a failure path.
    let _ = rx.await;
}

#[cfg(not(target_os = "macos"))]
async fn run_print_dialog(_file: Option<Location>) {
    if let Err(e) = dioxus::desktop::window().webview.print() {
        tracing::warn!("Failed to open print dialog: {e}");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::path::Path;

    use dioxus_desktop::wry::WebViewExtMacOS;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{define_class, msg_send, sel, DeclaredClass, MainThreadOnly};
    use objc2_app_kit::{
        NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob, NSWindow,
    };
    use objc2_foundation::{MainThreadMarker, NSSize, NSString, NSURL};
    use tokio::sync::oneshot;

    use crate::utils::pdf::TALLEST_PAGE_PT;

    /// 36pt = 0.5in page margins on every side (wry's default would be 0,
    /// making content touch the paper edges).
    pub(super) const MARGIN_PT: f64 = 36.0;

    /// WebKit lays a page out this much wider than the paper and shrinks it to
    /// fit, so a CSS pixel comes out as 0.8pt.
    const PRINT_SHRINK: f64 = 1.25;

    /// A print into a file, on paper made for the document.
    pub(super) struct Export<'a> {
        pub(super) file: &'a Path,
        /// How wide the text is set, in CSS pixels.
        pub(super) column: f64,
    }

    struct PrintDelegateIvars {
        on_done: RefCell<Option<oneshot::Sender<bool>>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "ArtoPrintDelegate"]
        #[thread_kind = MainThreadOnly]
        #[ivars = PrintDelegateIvars]
        struct PrintDelegate;

        impl PrintDelegate {
            #[unsafe(method(printOperationDidRun:success:contextInfo:))]
            fn print_operation_did_run(
                &self,
                _operation: *mut AnyObject,
                success: bool,
                _context_info: *mut c_void,
            ) {
                if let Some(tx) = self.ivars().on_done.borrow_mut().take() {
                    let _ = tx.send(success);
                }
            }
        }
    );

    impl PrintDelegate {
        fn new(mtm: MainThreadMarker, on_done: oneshot::Sender<bool>) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(PrintDelegateIvars {
                on_done: RefCell::new(Some(on_done)),
            });
            // Safety: plain NSObject init
            unsafe { msg_send![super(this), init] }
        }
    }

    thread_local! {
        /// Keep delegates alive while their print dialog is open.
        ///
        /// `runOperationModalForWindow:` does not retain its delegate, and
        /// dropping the delegate inside its own callback would free the
        /// object while its method is still on the stack. Instead, finished
        /// delegates (their sender already consumed) are swept when the next
        /// print starts.
        static ACTIVE_DELEGATES: RefCell<Vec<Retained<PrintDelegate>>> =
            const { RefCell::new(Vec::new()) };
    }

    /// Start a print operation for the current window as a window sheet.
    ///
    /// WKWebView's `printOperationWithPrintInfo:` must be run modal for a
    /// window (Safari-style sheet); `runOperation` is not supported. The
    /// `on_done` sender fires when the sheet closes; on failure paths it is
    /// dropped, which the receiver observes as an error.
    ///
    /// With `into`, the job is written to its file and no dialog is shown.
    pub(super) fn start_print_operation(
        title: Option<String>,
        into: Option<Export>,
        on_done: oneshot::Sender<bool>,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("Print operation must be started on the main thread");
            return;
        };

        // Sweep delegates whose print dialog has already closed.
        ACTIVE_DELEGATES.with(|delegates| {
            delegates
                .borrow_mut()
                .retain(|d| d.ivars().on_done.borrow().is_some());
        });

        let webview = dioxus::desktop::window().webview.webview();

        // Safety: objc runtime calls are unsafe
        unsafe {
            let responds: bool =
                msg_send![&*webview, respondsToSelector: sel!(printOperationWithPrintInfo:)];
            if !responds {
                tracing::warn!("WKWebView does not support printOperationWithPrintInfo:");
                return;
            }

            let window: Option<Retained<NSWindow>> = msg_send![&*webview, window];
            let Some(window) = window else {
                tracing::warn!("Webview is not attached to a window; cannot print");
                return;
            };

            // Copy the shared print info so setting margins does not mutate
            // the process-wide singleton that other print operations rely on.
            let shared_print_info = NSPrintInfo::sharedPrintInfo();
            let print_info: Retained<NSPrintInfo> = msg_send![&*shared_print_info, copy];
            print_info.setTopMargin(MARGIN_PT);
            print_info.setRightMargin(MARGIN_PT);
            print_info.setBottomMargin(MARGIN_PT);
            print_info.setLeftMargin(MARGIN_PT);

            let shows_dialog = into.is_none();
            if let Some(Export { file, column }) = into {
                let Some(url) = NSURL::from_file_path(file) else {
                    tracing::warn!(?file, "Not a path a print can be saved to");
                    return;
                };
                print_info.setPaperSize(NSSize::new(
                    column / PRINT_SHRINK + 2.0 * MARGIN_PT,
                    TALLEST_PAGE_PT,
                ));
                print_info.setJobDisposition(NSPrintSaveJob);
                let _: () = msg_send![
                    &*print_info.dictionary(),
                    setObject: &*url,
                    forKey: NSPrintJobSavingURL
                ];
            }

            let operation: Retained<NSPrintOperation> =
                msg_send![&*webview, printOperationWithPrintInfo: &*print_info];

            operation.setShowsPrintPanel(shows_dialog);
            operation.setShowsProgressPanel(shows_dialog);

            // The job title becomes the default file name for "Save as PDF"
            // (without it, every PDF would be suggested as "Arto.pdf").
            if let Some(title) = title {
                let title = NSString::from_str(&title);
                operation.setJobTitle(Some(&title));
            }

            // Allow the modal to detach from the current thread and be non-blocking
            operation.setCanSpawnSeparateThread(true);

            let delegate = PrintDelegate::new(mtm, on_done);
            ACTIVE_DELEGATES.with(|delegates| delegates.borrow_mut().push(delegate.clone()));

            let delegate_obj: &AnyObject = &delegate;
            operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window,
                Some(delegate_obj),
                Some(sel!(printOperationDidRun:success:contextInfo:)),
                std::ptr::null_mut(),
            );
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_suggested_as_a_pdf_of_the_same_name() {
        let file = Location::from(Path::new("/docs/guide.md"));
        assert_eq!(pdf_name(job_title(Some(&file))), "guide.pdf");
    }

    #[test]
    fn a_title_with_a_slash_stays_one_file_name() {
        assert_eq!(pdf_name(Some("I/O notes".to_string())), "I-O notes.pdf");
    }

    #[test]
    fn a_page_without_a_document_is_named_after_the_app() {
        assert_eq!(pdf_name(None), "Arto.pdf");
    }
}
