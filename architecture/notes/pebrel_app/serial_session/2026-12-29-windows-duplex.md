# Windows serial input during pending reads

## Status

Proposed for review.

## Context

Users report lag when typing on a serial console. Many devices echo a key only
after receiving it, so both halves of the round trip affect input feedback.

## Evidence

The reader and writer duplicated a synchronous handle to one COM device.
A read could serialize writes on that file object. The previous timeout tuple
also missed the documented first-byte mode in
[COMMTIMEOUTS](https://learn.microsoft.com/windows/win32/api/winbase/ns-winbase-commtimeouts).

## Decision

Use overlapped I/O with one manual-reset completion event per worker. Each
worker waits for its own operation to complete before reusing its buffer.
Use MAXDWORD for both read interval and multiplier, keeping a finite idle
timeout for shutdown. Keep the existing bounded writes and partial-write loop.

## Rejected alternatives

Polling an idle port more often increases wakeups. Local echo would obscure
the device's response and change the console's line editing behavior.

## Consequences

The transport owns two more event handles. USB buffering, device processing
time and driver-specific flow control still affect the round trip.

## Validation

Windows tests check the timeout tuple and use a local duplex pipe to exercise
writes while reads are pending. This covers Windows I/O ordering. Physical
COM round-trip timing requires hardware.

## Supersedes

Refines the Windows I/O path of [native serial transport](2026-10-13-native-serial-transport.md).

## Revisit when

A driver does not implement first-byte timeouts or bounded write completion.
