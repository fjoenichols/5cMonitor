# Support macOS with native platform modules under one shared app

The Mac version follows the reasoning of [ADR 1](0001-native-drawing-with-direct2d.md): the widget should add as little load as possible, so it draws with AppKit directly rather than through a cross-platform toolkit. What the Card does, from settings and Metrics to the Endpoint, is written once. `src/windows` and `src/mac` each provide the same set of names (a window, a tray icon, sensors and checks), and `platform` stands for whichever one is being built.

## Considered Options

- **A cross-platform toolkit for both**: less code, but heavier, and it would replace a Windows version that already works.
- **A separate Swift app**: the most natural on a Mac, but every Metric, setting and security rule would have to be kept the same twice.

## Consequences

- A change to `platform`'s names has to be made in both folders. CI builds both.
- Some Metrics have no honest equivalent on a Mac, so they are Unavailable there rather than estimated: Commit and Disk Load.
- Apple documents no way to read the GPU's temperature. We ask the SMC as other monitors do, which a future Mac may answer differently.
