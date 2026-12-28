# Fork-only Windows serial builds

## Status

Proposed for the serial branch in limitpea-hash/pebrel.

## Context

Serial console changes need a Windows build that can be tried against real COM devices.

## Evidence

The Windows job in [Preview](../../../.github/workflows/preview-packages.yml) uploads
conformance results. The [release workflow](../../../.github/workflows/release.yml)
also handles release preparation and publication, which a branch build does not need.

## Decision

A read-only [fork job](../../../.github/workflows/serial-windows.yml) runs on pushes
to the serial feature and its dedicated rebuild branches. Use the existing Windows
product and installer scripts with the manifest version. Keep the serial label and
source revision in artifact filenames so testers can identify a build without changing
the upstream version, product identity or update channel.

## Rejected alternatives

Changing the upstream release triggers would unnecessarily affect ordinary releases.
Uploading a single executable would omit required console and helper binaries.

## Consequences

There is no tag, published release, separate installation identity or signing secret.
The portable ZIP is preferable for side-by-side testing. Artifacts expire after 14 days.

## Validation

Run the platform check, serial tests and existing package checks. Check the source SHA
on the run and verify the downloaded files against SHA256SUMS. Hardware testing is separate.

## Supersedes

None.

## Revisit when

The standard preview workflow supplies downloadable Windows packages.
