# Serial pane lifetime and full output capture

## Status

Proposed for review.

## Context

Users need to revisit output and resume an interrupted device session in place.
A configurable scrollback limit must not discard exportable history.

## Evidence

A terminal Exit normally ends the event pump and closes the pane. A replacement
pane would lose both scrollback and the serial launch's temporary status.
The grid evicts lines independently of how long a connection has been open.

## Decision

Keep the display, mailbox and original launch in one pane. Open device handles
in the background. Attach workers only from the live view, with a fresh input
queue. Report disconnection after both workers have released the device. Keep
the serial event pump listening until its owner disappears. Gate retries while
opening. Only a deliberate close should retire this pane.

Append decoded device output to an anonymous buffered file per pane. Export
a bounded snapshot in chunks through a streaming terminal parser and atomically
publish the text file. Include connection boundaries and leave keyboard input
out of capture. The optional lines setting changes grid history alone.

## Rejected alternatives

A grid dump misses evicted text. Unbounded in-memory logs compete with grid
storage. Automatic reopen can reset hardware or reconnect to a different device.

## Consequences

The temporary file grows with incoming data. Log errors must prevent a false
success but cannot break live device use. An export holds the file alive until
the snapshot finishes. A new application session starts with an empty log.

## Validation

Serial tests exercise repeated disconnects and retry controls, queue isolation
on a Unix PTY, limited scrollback, split escape sequences, extended logs and
failed exports. Physical USB disconnect timing depends on the platform driver.

## Supersedes

Extends [one-time connections](2026-12-29-transient-connections.md) and
[Windows duplex I/O](2026-12-29-windows-duplex.md).

## Revisit when

Binary recording, capture retention policies or automatic reconnect are introduced.
