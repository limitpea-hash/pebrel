# Serial console profiles and local controls

## Status

Proposed for review.

## Context

The existing serial path already owns bounded I/O, restoration and host-list escaping.
A serial console also needs device discovery, flow control, editable lines and GBK.

## Evidence

The [original transport](2026-10-13-native-serial-transport.md) treats every byte as data.
The partial-write regression sends all control bytes. Intercepting Ctrl+A globally breaks it.

## Decision

Extend the destination with optional comma-separated flags. New form entries opt into
local shortcuts via `keys`. Bare entries retain transparent input. Store initial choices
with the profile, keep runtime toggles local to the current session. The editor owns
one cancellable scan, with no device open during discovery. Native adapters own flow
control. Use the already locked encoding_rs crate directly for stateful GBK decoding
and encoding. Keep decoder state across reads, discard it on codec changes. Only the
writer owns the editable line. Local feedback goes to the terminal, never the wire.

## Rejected alternatives

- A global last-used registry key mixes devices and cannot restore individual panes.
- A second terminal process duplicates lifecycle and input handling.
- Independent per-read conversion corrupts split multibyte characters.
- Probing by opening each device can reset attached boards.

## Consequences

Text mode holds up to 64 KiB per unfinished line. Raw UTF-8 mode passes through the
original input buffer. Explicit local controls reserve Ctrl+A, doubled for literal input.
Serial profiles with new flags need this version of the parser.

## Validation

See the parser, console, PTY and settings regressions. Physical handshake timing
and driver-specific rates require native hardware checks.

## Supersedes

Extends [native serial transport](2026-10-13-native-serial-transport.md).

## Revisit when

A device requires a binary transfer protocol or additional character sets.
