# OpenHarmony arm64

Use Cargo 1.97 or newer (for a private `resolver.lockfile-path`), Python 3,
the Rust `aarch64-unknown-linux-ohos` target and the DevEco Studio NDK.
The config defaults to the macOS installation at `/Applications/DevEco-Studio.app`.
Run from the repository root with the OHOS store, mobile UI and login changes present.

```sh
.jit/sources.sh
.jit/ohos/prepare-makepad-ohos.sh
cargo --config .jit/ohos/cargo-ohos.toml rustc --lib --crate-type=cdylib \
    --target aarch64-unknown-linux-ohos --no-default-features --features mobile
python3 .jit/ohos/verify-elf.py
cp target/aarch64-unknown-linux-ohos/debug/librinx.so \
   target/aarch64-unknown-linux-ohos/debug/libmakepad.so
```

The standalone Makepad shell owns N-API registration. Package the library as
`entry/libs/arm64-v8a/libmakepad.so`, import it from `'libmakepad.so'` and use
`libraryname: 'makepad'` on the XComponent. The same module exposes the app's
`#[napi]` functions. Call `rinxInitOhosEnv` before `start`. The optional Want
launch parameters are ignored unless explicitly enabled at compile time.

The preparation script reads the Desktop pin and overlays the GLES HAL, drawing
code and matching libraries from OctoSense-org/makepad's `mate/ohos-hal` commit
`7c349c6e2aacf258b52b032d5932b92cac7d7d25`. This keeps the Desktop fork's
Markdown, Splash and editor APIs. Re-run preparation after dependency changes.
The generated `.sources/makepad-ohos` and `.sources/ohos-deps` are disposable.
Use the OHOS config only for the device target. The usual desktop command
continues to resolve the original sources and lockfile.

Robius location, URI launching, picking and sharing report unsupported on this
target. ArkTS handles mobile OAuth and private export separately. Fontique
can use explicitly registered fonts without desktop fontconfig.

The ELF check compares strong imports with the installed NDK stubs and checks
OHOS/N-API functions against header annotations through API 12. It cannot
establish runtime behavior or device capabilities. Run the packaged application
on supported devices for those checks.
