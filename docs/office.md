<!-- @author Cristian Encarnacion -->
# Office exports on Windows

The same JRXML works with the CLI, Rust (`Format::Docx`, `Format::Pptx`),
Python (`format="docx"` or `format="pptx"`) and npm (`{ format: "docx" }` or
`{ format: "pptx" }`). For example, from the repository root, with the CLI on PATH:

```sh
ferroreport render fixtures/01-employee-list/report.jrxml -d fixtures/01-employee-list/data.json --format docx -o employees.docx
ferroreport render fixtures/01-employee-list/report.jrxml -d fixtures/01-employee-list/data.json --format pptx -o employees.pptx
```

## Cold starts, ferroreport 1.9.0 and Node.js

Median milliseconds for a new process to produce one file, including startup,
library loading, reading UTF-8 JSON, layout, compression and writing the file.
This is the cold measurement from [bench_all.py](../tools/bench_all.py).
A service that keeps a renderer or JavaScript modules in memory has different costs.
The CLI parses a JRXML template on each invocation. Node uses the layout code in
[bench_office.cjs](../tools/bench_office.cjs), loading only the library being measured.
Each pair runs once before measurement, then five times in alternating order.
The OS file cache is left enabled. Files are overwritten in the same directory.

| Workload | Format | Node library | Rust ms | Node ms | Node time / Rust time | Rust bytes | Node bytes |
|---|---|---|---:|---:|---:|---:|---:|
| 10 pages | DOCX | docx | 81.4 | 250.6 | 3.08× | 4619 | 9906 |
| 10 pages | PPTX | pptxgenjs | 72.6 | 288.0 | 3.97× | 17587 | 125016 |
| 10 pages | PDF | pdfkit | 70.7 | 440.0 | 6.22× | 5503 | 7255 |
| 10 pages | XLSX | exceljs | 70.5 | 1664.2 | 23.61× | 5955 | 7824 |
| 1,000 rows | DOCX | docx | 90.4 | 428.1 | 4.74× | 45412 | 25433 |
| 1,000 rows | PPTX | pptxgenjs | 131.6 | 463.8 | 3.52× | 123469 | 2852756 |
| 1,000 rows | PDF | pdfkit | 96.9 | 536.9 | 5.54× | 37693 | 44474 |
| 1,000 rows | XLSX | exceljs | 113.7 | 1758.0 | 15.46× | 41690 | 30894 |

Windows 11 Pro x64 build 26300, Intel Core i7-13620H, 16 GB RAM, Rust 1.100.1
(MSVC, workspace release profile), Node.js 22.14.0. The library versions are pinned
in the setup command below. Results include filesystem and module-loading costs on
this machine. They do not predict server throughput.

The first case has one record per page, a bold heading, three text lines and a footer.
The second has 1,000 records in three columns, 25 per page, with repeated page and
column headings and a footer. Both use 612 × 792 pt pages. Amounts are preformatted
strings such as `RD$ 1200.00`. All writers read the same records, including
`¿Qué cambió?` and `José Muñoz`. The outputs share the same text and differ in formatting and compression.
PDFKit uses its built-in Helvetica. Word uses fixed-height tables for the report.
PowerPoint uses editable text boxes at the locations of the report cells. Excel uses
one sheet with repeated headings.

## Reproducing the run

PowerShell, from the repository root. Installation and dependency fetching are
one-time setup. Neither the measurements nor the tests require a network connection.

```powershell
cargo build --locked --release -p ferroreport-cli
npm install --prefix target/local/node --ignore-scripts --no-audit --no-fund docx@9.18.0 pptxgenjs@4.0.1 pdfkit@0.21.0 exceljs@4.4.0
$env:NODE_PATH = "$PWD\target\local\node\node_modules"
node tools/bench_office.cjs target/release/ferroreport.exe 5
py -3 tools/verify_office.py  # uses Poppler's pdfinfo
cargo test --offline -p ferroreport --lib ooxml::tests
# On Windows with desktop Word and PowerPoint
./tools/check_office.ps1
./tools/check_office.ps1 -Engine node
```

## What to check

The verifier checks the PDF page count and matches all 50 or 3,200 text values in each
DOCX, PPTX and XLSX against the expected sequence for that case.
The fixtures, JSON inputs and outputs go under `target/office`. The Office check opens
the files read-only via the installed applications and verifies the page or slide count,
all record identifiers in order, accents and the last amount. The Rust tests also check
page boundaries, repeated headings, relationships, content types, XML parsing, heading
levels and list labels across styled runs.

On Windows, Word 16.0 opened the two DOCX files from each generator with 10 and
40 pages. PowerPoint 16.0 opened the PPTX files with 10 and 40 slides. All eight
files passed the text checks above. Microsoft Open XML SDK 3.3.0's OpenXmlValidator
reported zero errors in 20 ferroreport packages (DOCX and PPTX for the two cases
and fixtures 01, 08, 15, 27, 46, 63, 71 and 96). This covers images reused across
drawings, styled cells, lists, links and tables that break across pages.
LibreOffice was not installed on this machine. XLSX style conformance is tracked
separately in [#298](https://github.com/cristianEncarnacion/ferroreport/issues/298).
