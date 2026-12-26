# Draw the Card natively with Direct2D

The widget is always running and measures system load, so it should add as little load as possible itself. We draw the Card with Win32 and Direct2D directly from Rust, accepting more code in exchange for low overhead and direct control over transparency, click-through and always-on-top behaviour.

## Considered Options

- **egui**: quicker to build, but a general-purpose app toolkit is more than a six-row card needs.
- **Tauri**: easy to style with web technology, but it keeps a browser engine running in the background.

## Consequences

This part of the widget only runs on Windows (see [ADR 2](0002-one-app-with-native-platform-modules.md) for macOS), and any future settings window would need its own UI approach.
