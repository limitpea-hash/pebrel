# Serial pane lifetime and full output capture

## Status

Proposed for review.

## Context

Users need to revisit output and resume an interrupted device session in place.
The same per-pane line count must limit both scrollback and exported records.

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

Pass decoded device output through a streaming terminal parser into a per-pane
line ring. Share the configured limit with grid history. Count real line breaks,
including partial final lines and connection markers. Exclude keyboard input.
Share finished lines with an export snapshot and publish the text atomically.

## Rejected alternatives

A grid dump changes with window width. A growing temporary recording retains
output older than the requested limit. Automatic reopen can reset hardware or reconnect to a different device.

## Consequences

Memory usage varies with line length. Repeated exports do not consume the
record. A new application session starts with an empty log. A wrapped display
line can occupy several grid rows while remaining one line in the export.

## Validation

Serial tests exercise repeated disconnects and retry controls, queue isolation
on a Unix PTY, limited scrollback, split escape sequences, trailing partial lines and
last-N exports. Physical USB disconnect timing depends on the platform driver.

## Supersedes

Extends [one-time connections](2026-12-29-transient-connections.md) and
[Windows duplex I/O](2026-12-29-windows-duplex.md).

## Revisit when

Binary recording, capture retention policies or automatic reconnect are introduced.
