# Sidecar binaries

Tauri's `bundle.externalBin` expects the hook helper here before `tauri build`:

```
crates/app/binaries/winisland-hook-x86_64-pc-windows-msvc.exe
```

`scripts/prepare-release.ps1` builds `winisland-hook.exe` and copies it to that
name. The `.exe` files are intentionally git-ignored; they are produced from
`crates/helper` on every release build.
