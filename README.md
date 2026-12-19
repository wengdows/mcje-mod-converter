# MCJE Mod Converter

A small, non-commercial desktop and Android utility that updates local Minecraft
Java mods to a build that matches a chosen Minecraft version and mod loader.

The tool never patches or rewrites `.jar` bytecode. It reads mod metadata from
local files, looks the project up on public mod platforms, and downloads the
official file that matches the selected Minecraft version and loader.

## Features

- Reads mod metadata from local `.jar` files (`fabric.mod.json`, `quilt.mod.json`,
  `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`, `mcmod.info`).
- Lets the user pick a target Minecraft version and mod loader; available values
  are fetched from live APIs instead of being hard-coded.
- Resolves the matching file through providers, in order:
  1. Modrinth API v2 (SHA-512 reverse lookup, then strict project search)
  2. CurseForge API (official endpoint with an API key, or the public MCIMirror
     compatibility mirror when no key is configured)
- Multi-threaded detection and download with cancellation.
- Export to a folder or as a ZIP, with rename / skip / overwrite policies.
- Keeps temporary files in a hidden workspace and cleans it up afterwards.

## CurseForge API usage

This project uses the CurseForge API only for Minecraft (`gameId=432`):

| Purpose | Endpoint |
| --- | --- |
| Find a project by slug / name | `GET /v1/mods/search` |
| List files for a project | `GET /v1/mods/{modId}/files` |
| Resolve a download URL | `GET /v1/mods/{modId}/files/{fileId}/download-url` |

Behaviour and limits:

- A few requests per user session; search results are cached in memory.
- No crawling, no bulk mirroring, no resale of data.
- Files are only downloaded when the API returns a download URL for a file that
  the author made available; files without distribution permission are skipped.
- Downloads are attributed to this application through the API key.
- No telemetry or user data is collected.

When no API key is configured, the app falls back to a public compatibility
mirror (`mod.mcimirror.top`) that proxies the same official API shape.

## Project layout

```
windows/   Rust + eframe/egui desktop application
android/   Java single-Activity application (SAF, OkHttp, RecyclerView)
icons/     Application icon sources
tools/     Icon generation script
MCJE模组转版本-使用说明书.txt   End-user manual (Chinese)
```

## Build

Windows (cross-compiled from Linux, or natively on Windows):

```
cd windows
cargo build --release --target x86_64-pc-windows-gnu
```

Android (JDK 17 + Android SDK 34):

```
cd android
# create local.properties with sdk.dir=/path/to/android-sdk
gradle assembleRelease
```

## Privacy

The application collects no analytics, no identifiers and no usage data. It only
performs the HTTP requests needed to resolve mod files for the user.

## Disclaimer

This is a personal, non-commercial tool. Mod files remain the property of their
authors and are subject to their own licenses. The tool does not host or
redistribute mod files.

## License

MIT, see [LICENSE](LICENSE).
