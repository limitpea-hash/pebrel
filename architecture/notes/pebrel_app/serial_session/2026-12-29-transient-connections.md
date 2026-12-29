# One-time serial connections

## Status

Proposed for review.

## Context

A user testing a port may want to open the draft once without saving a profile,
changing an existing baud rate, or reopening the device on application startup.

## Evidence

The normal host launch path remembers the destination. Workspace snapshots
independently capture both each pane's launch and the original tab launch.

## Decision

Use a separate settings route for serial devices and filter the shared host list
by scheme. Validate the editor draft and emit a dedicated event for Connect.
Carry the temporary flag in memory through pane creation and duplication.
Prune temporary leaves from snapshots and replace a temporary tab identity
with the first surviving launch. Skip an empty tab.

## Rejected alternatives

Skipping the editor save alone still writes recent destinations. Dropping an
entire mixed tab loses other terminals. A second profile store needs migration.

## Consequences

Saved connections retain their existing format and restore behavior. A temporary
session requires re-entering parameters after closing it.

## Validation

GPUI tests cover independent navigation, invalid input, adding a temporary
connection and editing one without changes to settings or profile bytes.
Split-tree tests cover both mixed and temporary-only layouts.

## Supersedes

Extends [serial console profiles](2026-12-28-serial-console.md).

## Revisit when

Additional connection types support temporary launches or a new snapshot
writer is introduced.
