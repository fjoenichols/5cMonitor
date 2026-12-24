# System Monitor Widget

A small, always-present desktop card that shows how hard one Windows 11 PC is working, without getting in the way of other windows.

## Language

### Presence

**Card**:
The single small vertical panel that holds every Metric.
_Avoid_: Window, overlay, panel, gadget

**Resting**:
The Card's normal state: visible above other windows, but faint.
_Avoid_: Idle, inactive, dimmed

**Focused**:
The Card at full clarity because the pointer is over it. It says nothing about keyboard focus.
_Avoid_: Active, hovered, selected

**Hidden**:
The Card is not visible at all, although the widget is still running.
_Avoid_: Closed, minimised, off

**Suppressed**:
Not visible because a fullscreen app occupies the Card's monitor. Unlike Hidden, the user did not ask for it, and it ends when the fullscreen app does.
_Avoid_: Auto-hidden, paused

**Locked**:
The Card's normal state, in which clicks pass through to whatever is beneath it.
_Avoid_: Pinned, fixed

**Moving**:
The temporary state in which the Card accepts the pointer so it can be dragged to a new position.
_Avoid_: Unlocked, edit mode

### Measurements

**Metric**:
One kind of measurement shown on the Card, such as CPU load or GPU temperature.
_Avoid_: Stat, sensor, counter

**Reading**:
The value of a Metric at one moment.
_Avoid_: Sample, data point

**Capacity**:
The most a Metric can reach on this PC, such as total memory. Temperature and Throughput have none.
_Avoid_: Maximum, limit, peak

**Unavailable**:
The state of a Metric that has no current Reading. It is distinct from a Reading of zero.
_Avoid_: Zero, error, N/A

**History**:
The recent Readings of a Metric, covering about the last 60 seconds.
_Avoid_: Log, trend, graph

**Temperature**:
The GPU's temperature. CPU temperature is not currently a Metric.
_Avoid_: System temperature

**Throughput**:
The current download and upload rates across Physical Adapters, not a running total.
_Avoid_: Bandwidth, usage, network speed

**Physical Adapter**:
A network adapter backed by real hardware, as opposed to one created by WSL, Hyper-V or a VPN.
_Avoid_: Interface, connection

**High**:
The state of a Metric whose Reading is at or above its amber threshold. Throughput is never High.
_Avoid_: Alert, warning, critical
