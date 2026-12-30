//! Minimal standalone guardian executable for supervised provider processes.
//!
//! Links only `hagency-platform` (no Makepad GUI, WebKit, or Matrix SDK) so
//! each supervised agent process tree maps ~1 MB instead of the full Desktop
//! binary. On macOS it also serves the disposable PDFKit document-extraction
//! worker using `hagency_platform::pdf_text`.

#[cfg(unix)]
fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "guardian") {
        if hagency_platform::run_guardian().is_err() {
            std::process::exit(1);
        }
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(status) = macos_document_worker::run_if_requested(&args) {
        std::process::exit(status);
    }
    eprintln!("usage: hagency-guardian guardian");
    std::process::exit(2);
}

#[cfg(not(unix))]
fn main() {
    eprintln!("hagency-guardian is only supported on Unix platforms");
    std::process::exit(78);
}

#[cfg(target_os = "macos")]
mod macos_document_worker {
    use serde::Serialize;
    use std::ffi::OsString;
    use std::io::{Read, Write};

    const WORKER: &str = "--hagency-extract-document";
    const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
    const MAX_TEXT_BYTES: usize = 128 * 1024;
    const MAX_PAGES: usize = 200;
    const MAX_RESULT_BYTES: usize = MAX_TEXT_BYTES * 6 + 4096;

    #[derive(Serialize)]
    struct Text {
        text: String,
        complete: bool,
        pages_read: usize,
        total_pages: usize,
    }

    impl Text {
        fn append(&mut self, text: &str) -> bool {
            let remaining = MAX_TEXT_BYTES.saturating_sub(self.text.len());
            let mut end = text.len().min(remaining);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            self.text.push_str(&text[..end]);
            if end < text.len() {
                self.complete = false;
            }
            end == text.len()
        }
    }

    pub(super) fn run_if_requested(args: &[OsString]) -> Option<i32> {
        if args.get(1).is_none_or(|arg| arg != WORKER) {
            return None;
        }
        Some(if args.len() != 2 {
            1
        } else {
            match worker() {
                Ok(()) => 0,
                Err(reason) => {
                    eprintln!("{reason}");
                    1
                }
            }
        })
    }

    fn worker() -> Result<(), &'static str> {
        use rustix::process::{Resource, Rlimit, setrlimit};
        setrlimit(
            Resource::Cpu,
            Rlimit {
                current: Some(15),
                maximum: Some(15),
            },
        )
        .map_err(|_| "parser_cpu_limit_unavailable")?;
        let mut bytes = Vec::new();
        std::io::stdin()
            .take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "parser_input_failed")?;
        if bytes.len() > MAX_FILE_BYTES || !bytes.starts_with(b"%PDF-") {
            return Err("invalid_pdf_input");
        }
        let mut result = Text {
            text: String::new(),
            complete: true,
            pages_read: 0,
            total_pages: 0,
        };
        let mut has_text = false;
        result.total_pages =
            hagency_platform::pdf_text::visit(&bytes, MAX_PAGES, |page, text| {
                has_text |= !text.trim().is_empty();
                result.pages_read += 1;
                result.append(&format!("\n[Page {page}]\n{text}"))
            })
            .map_err(|_| "pdf_unreadable_or_protected")?;
        result.complete &= result.pages_read == result.total_pages;
        if !has_text {
            result.text.clear();
        }
        let output = serde_json::to_vec(&result).map_err(|_| "parser_output_failed")?;
        if output.len() > MAX_RESULT_BYTES {
            return Err("parser_output_limit");
        }
        std::io::stdout()
            .write_all(&output)
            .map_err(|_| "parser_output_failed")
    }
}
