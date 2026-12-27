# ScanPilot third-party notices

ScanPilot's original source and portable distribution are licensed under
**AGPL-3.0-or-later**, as stated in `Cargo.toml` and `LICENSE`. Its PDF worker loads
PyMuPDF/MuPDF, which Artifex distributes under GNU AGPL version 3 or a separately
purchased commercial license. Process separation is not a licensing exemption.
An integrated distribution must satisfy the applicable AGPL obligations,
including complete corresponding source and required notices, or have a suitable
commercial license. Do not redistribute an MIT-only binary package containing
this PDF backend. `build-and-copy.ps1 -CreateZip` requires explicit
`-AcknowledgeAgpl`; that flag records acknowledgement, not legal clearance.
Third-party components retain their own licenses; this notice does not waive
Artifex's requirements.

## Portable PDF/OCR runtime

| Component | Pinned version | License and provenance |
|---|---|---|
| CPython embedded, Windows AMD64 | 3.12.10 | Python Software Foundation License and bundled dependency notices; https://www.python.org/downloads/release/python-31210/ |
| pip (runtime preparation only) | 25.0.1 | MIT; https://pypi.org/project/pip/25.0.1/ |
| PyMuPDF | 1.26.7 | AGPL-3.0 or Artifex commercial license; https://pypi.org/project/PyMuPDF/1.26.7/ and https://github.com/pymupdf/PyMuPDF |
| Bundled MuPDF | 1.26.12 | AGPL-3.0 or Artifex commercial license; https://mupdf.com/downloads/archive/mupdf-1.26.12-source.tar.gz |
| Tesseract UB Mannheim Windows build | 5.4.0.20240606 | Apache-2.0 for Tesseract; bundled libraries retain their own licenses; https://github.com/UB-Mannheim/tesseract/releases/tag/v5.4.0.20240606 (the university download mirror returned HTTP 403) |
| Tesseract German/English fast traineddata | 4.1.0 | Apache-2.0; https://github.com/tesseract-ocr/tessdata_fast/tree/4.1.0 |

`scripts/prepare-runtime.ps1` copies upstream licenses and distribution metadata
to `resources/licenses`, retains the PyMuPDF source distribution, and records
downloaded SHA-256 values in `resources/runtime-sha256.json`. CPython, Tesseract,
the German/English traineddata, PyMuPDF's Windows wheel and PDF source archives
are checked against pinned hashes. CPython's executable
must carry a valid Python Software Foundation Authenticode signature. Downloads
use HTTPS. The Tesseract release is extracted with a locally installed official
7-Zip; its installer is never executed. A release manifest hash records
provenance but is not a substitute for an independently authenticated upstream
signature. Tesseract binary dependencies include Leptonica and image/compression
libraries, and may include GCC runtime components; retain every upstream license,
notice, and runtime exception in the extracted distribution.
The exact extracted PE filename/hash/version inventory is written to
`resources/licenses/Tesseract-binary-inventory.json`; a blank upstream version
field remains blank, rather than inventing a package version.

The verified Tesseract runtime reports Leptonica 1.84.1, giflib 5.2.1,
libjpeg-turbo 3.0.1 (libjpeg ABI 8d), libpng 1.6.43, libtiff 4.6.0,
zlib 1.3, libwebp 1.4.0, OpenJPEG 2.5.2, libarchive 3.7.4,
zlib 1.3.1 (archive linkage), liblzma 5.6.1, bzip2 1.0.8,
LZ4 1.9.4 and Zstandard 1.5.6. See the saved
`Tesseract-runtime-versions.txt` for the actual executable's report.
The upstream installer does not include complete notices/source for every DLL.
Its additional GPL/LGPL dependency redistribution obligations must be reviewed
before public binary redistribution; supplied Apache notices alone do not cover
those libraries.

PyMuPDF contains the MuPDF library, fonts and other third-party code. Its source
distribution does not include MuPDF itself; preparation separately downloads the
matching complete MuPDF 1.26.12 source release and its COPYING notice.
Before public redistribution, review those archives, the binary's exact build
dependencies and corresponding source requirements; the build acknowledgement
does not guarantee completeness for every distributor's circumstances.

## Rust dependencies

The packaging script obtains the exact resolved package/license inventory from
`cargo metadata --locked`, writes it to
`resources/licenses/rust/dependencies.json`, and copies each package's root
LICENSE/COPYING/NOTICE files. The portable ZIP includes the app source and
`cargo vendor --locked` dependency source under `source/`. See each dependency's
own notice for its terms; the inventory does not replace those terms.
SQLite, bundled through rusqlite/libsqlite3-sys, is public domain.

## Windows integration artifacts

Enabling login launch creates the current user's
`Software\Microsoft\Windows\CurrentVersion\Run\ScanPilot` value; disabling it
removes that value. Notification registration creates per-user
`Software\Classes\AppUserModelId\ScanPilot.Desktop` and
`Software\Classes\scanpilot` protocol keys. They require no administrator rights.
If the portable directory moves, start ScanPilot once from the new location to
update the protocol command. Toasts are genuine WinRT notifications, delivered
subject to Windows notification settings and focus-assist policy. Toast action
uses only a validated document ID and always opens review; it never files a PDF.
Activation while running uses a bounded loopback-only IPC channel on port 47639;
a conflicting unrelated application causes a clear startup error. The Windows
native diagnostic has verified WinRT delivery and matching Notification Center
history on the development machine, then removed only its synthetic diagnostic
notification. Interactive clicking/restart activation and behavior on other
Windows editions still require manual verification.

## Original artwork

`assets/scanpilot.svg`, `.png` and `.ico` are original ScanPilot artwork: a
teal/cyan document and compass. They contain no downloaded logo or stock art and
are distributed under the same AGPL-3.0-or-later terms as ScanPilot's original source.

`assets/move-to-archive.svg` is original hand-authored vector artwork (document,
arrow and archive folder), distributed under those same terms. It contains no
downloaded icon or stock art.
