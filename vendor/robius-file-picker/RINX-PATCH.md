Source: project-robius/robius cca3cc3dc99d8fcb6c69a127cd28d47ba8f3e3eb, crates/file-picker (MIT).

Rinx adds a guarded Android save: revalidate account/instance authority on the save worker immediately before opening the selected content URI for writing. Ordinary picker calls retain their behavior. Cancel/error/completion removes the guard. Workspace dependencies are resolved to the original versions and pinned source.

On macOS, `run_dialog_then` starts the callback's worker on the calling thread and runs only the dialog in the main thread's GCD block, which hands its result to that worker. Upstream starts the worker inside the GCD block; under a host that runs the app's code on a thread of its own (Makepad's JIT runner), such a worker is outside the app's context and its actions and popups are lost.

On OpenHarmony, initialize `ohos::set_temp_dir` with the ability's private temp
directory. Poll `ohos::take_picker` for a single document, image, video or mixed
media request. Call `ohos::finish_picker` once with its ID and a read-only regular
file descriptor for the user's selection (status 0), cancellation (1) or failure
(2). Close the caller's descriptor even when a stale result is rejected. The
worker waits up to five minutes for the ability, then reports a timeout if no
reply arrived. On success it streams the duplicate into a private directory.
Saving is unsupported. Unix unit tests exercise this bridge without opening UI.

Owned temporary files now share one cleanup guard across all `PickedFile` and
`LocalFile` clones, including iOS temporary copies. Dropping an unused result
also cleans it up. Explicit `into_path` transfers cleanup to the caller.
