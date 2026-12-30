//! Standalone headless Hagency Owner Daemon executable.
//!
//! Links only the headless `hagency` library (zero Makepad GUI, WebView, shader,
//! or desktop UI dependencies) so background per-user hosting (`daemon run`)
//! runs with a minimal process footprint while remaining 100% compatible with
//! `daemon install`, LaunchAgent/systemd services, and direct CLI subcommands.

fn main() {
    if let Some(result) = hagency::native_owner::run_guardian_if_requested() {
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    std::process::exit(hagency::daemon::cli::run_standalone());
}
