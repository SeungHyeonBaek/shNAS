# LibreOfficeKit stable C API headers

The unmodified headers and MPL 2.0 license in this directory come from the
`libreoffice-25.2.5.2` tag of the official LibreOffice source repository. The
renderer image pins the matching LibreOffice `25.2.5.2-r0` packages.

Source: <https://github.com/LibreOffice/core/tree/libreoffice-25.2.5.2/include/LibreOfficeKit>

| File | SHA-256 |
| --- | --- |
| LibreOfficeKit.h | c98fd6e992a2f08c031568957322ecbca1be624720928457d22539243d404ac0 |
| LibreOfficeKitTypes.h | 6f321c9b328447ef6c39cbf132b1b7e8b519357b4a7705f45c60a83324e7d2d3 |
| COPYING.MPL | 1f256ecad192880510e84ad60474eab7589218784b9a50bc7ceee34c2b91f1d5 |

`scripts/native/office_convert.c` uses only the stable document-load and save
interfaces and checks the runtime struct sizes before reading method pointers.
No unstable rendering API is enabled. The adapter is compiled separately so the
static musl shNAS server does not need to load dynamic LibreOffice libraries.
