# Implementation and verification

The reference is [samgum/Aegisub at 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf), SGMY 3.5.1. Earlier green runs covered a smaller test suite. Full parity remains an open goal.

- [Audit and visual review](docs/AUDIT_GAPS.md) records the baseline findings, what changed, and which tasks still need evidence.
- [Coverage by subsystem](docs/parity/PARITY_MATRIX.md) separates executed tests from physical-device and third-party compatibility.
- [CI history](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml) identifies the commit, job status, and artifacts. Download all platform packages from the same commit when comparing behavior.
- [Android integration](docs/audit-android.md) records the exact emulator APK and driver revisions. The distribution APK excludes the instrumented keyboard.
- [Packaging](docs/audit-packaging.md) describes installer checks and signing. No public release or notarization is implied by a package build.

For the older record, see [the baseline tracker at 1d650fa](https://github.com/samgum/aegisub-rust/blob/1d650fa/PROGRESS.md).
