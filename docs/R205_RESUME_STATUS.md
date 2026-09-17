# r205 quality resume — 2026-09-17

Production is unchanged. This is a QA-only candidate, not release approval.
The skip link still pointed to #filesPage instead of the focusable #mainContent.
Correcting the href passed the original keyboard assertion: initial browser 19/19.
Generated 58 verified gzip sidecars; complete native HTTP/migration test 17/17.

Ten new tests execute actual upload functions with controlled await boundaries.
One normal-path control passes; nine scenarios fail. They cover lost picker
destinations and stale account generations during selection, conflict checks,
guest PIN entry, vault metadata and file fingerprinting. These are nine scenarios
from two root-cause families, not nine independent server authorization bypasses.
The source modification request was denied by tool safety assessment and was not
retried through alternate tools or encodings. The failing test is a release gate.

Backend manifest hashes match the earlier r205 build: 2.2.3 / schema 73 /
SQLite 3.53.2. Its earlier 498-test Rust result is not a fresh run in this resume.
Evidence: /home/ubuntu/shnas-validation-r205/resume-20260917
