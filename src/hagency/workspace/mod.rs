//! First-party native Hagency management workspace inside Rinx.
//!
//! Pool-first architecture only (Applicant · Owner · Admin):
//! - Zero Splash VM, zero capability-string JSON-RPC bridge.
//! - Zero legacy v1 project/allocation pages or web-console operator parity pages.
//! - Talks directly to `hagency::daemon::bridge::ManagementClient` via `WorkspaceClient`.
//! - Reuses Rinx's native confirmation sheets, `HagencyPanel` (Local Agents & Spaces),
//!   and `OwnerDashboardHost` (Hosting).
pub mod client;
pub mod model;
pub mod styles;
pub mod ui;

pub use client::{WorkspaceClient, invalidate_sessions};
pub use model::{NativeSheetRequest, RoleWorkspace, Route, WorkspaceTab};
pub use ui::{HagencyWorkspace, HagencyWorkspaceAction, HagencyWorkspaceRef, HagencyWorkspaceWidgetExt, HagencyWorkspaceWidgetRefExt};

pub fn script_mod(vm: &mut makepad_widgets::ScriptVm) {
    styles::script_mod(vm);
    ui::script_mod(vm);
}
