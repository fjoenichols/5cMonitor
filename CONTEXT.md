# System Monitor Widget

A small card on the desktop that shows how hard one Windows 11 PC or Mac is working, without getting in the way of other windows.

## Language

### Presence

**Card**:
The single small vertical panel that holds the Metrics the user chose to show.
_Avoid_: Window, overlay, panel, gadget

**Behind**:
The Card's normal place: on the desktop, under every other window.
_Avoid_: Back, bottom, pinned to desktop

**In Front**:
The Card is over every other window because the user asked to see it. It stays there until sent back.
_Avoid_: Topmost, raised, shown

**Hidden**:
The Card is not on screen at all, although the widget is still running. A Card covered by a window is Behind, not Hidden.
_Avoid_: Closed, minimised, off

**Resting**:
The Card's normal, faint look while it is Behind.
_Avoid_: Idle, inactive, dimmed

**Focused**:
The Card at full clarity, because the pointer is over it or it is In Front. It says nothing about keyboard focus.
_Avoid_: Active, hovered, selected

**Locked**:
The Card's normal state, in which clicks pass through to whatever is beneath it.
_Avoid_: Pinned, fixed

**Moving**:
The temporary state in which the Card accepts the pointer so it can be dragged to a new position.
_Avoid_: Unlocked, edit mode

### Measurements

**Metric**:
One kind of measurement, such as CPU load or drive health. The Card shows only the chosen ones.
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

**Built-in Graphics**:
A GPU inside the processor, which borrows the PC's memory. Its VRAM includes what it can borrow.
_Avoid_: iGPU, integrated card, onboard

**Temperature**:
The GPU's temperature. CPU temperature is not currently a Metric.
_Avoid_: System temperature

**Throughput**:
The current download and upload rates across Physical Adapters, not a running total.
_Avoid_: Bandwidth, usage, network speed

**Disk Load**:
The share of time a disk is busy. The Card shows the busiest disk's. It is not how full a disk is. Always Unavailable on a Mac.
_Avoid_: Disk usage, disk space

**Space**:
How full a drive is. The Card shows the fullest fixed drive.
_Avoid_: Disk usage, Disk Load

**Latency**:
How long a disk takes to complete one operation. The Card shows the slowest disk's. It says nothing about the network.
_Avoid_: Ping, lag, response time

**Ping**:
How long the internet takes to answer. When it doesn't, the Card names what is out of reach: the router or the internet.
_Avoid_: Latency, lag

**Commit**:
Memory Windows has promised to apps, whether or not they use it yet. Its Capacity is RAM plus the page file. Always Unavailable on a Mac.
_Avoid_: Virtual memory, RAM

**IOPS**:
Disk operations completed each second, with reads and writes counted apart.
_Avoid_: Disk speed, disk throughput

**Endpoint**:
The optional address where Prometheus reads the Metrics. It is off until the user switches it on.
_Avoid_: Server, API, exporter

**Physical Adapter**:
A network adapter backed by real hardware, as opposed to one created by WSL, Hyper-V, AirDrop or a VPN.
_Avoid_: Interface, connection

**High**:
The state of a Metric that needs a look: its Reading is at or above its amber threshold, or reports any problem. Throughput, IOPS, uptime and the busiest apps are never High.
_Avoid_: Alert, warning, critical
