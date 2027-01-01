# Espressif MCP servers: evaluation for panicor (ESP32-C5)

Status: research only (2026-12-04). Nothing was installed or connected, and no tool was queried.

## 1. What Espressif offers

| Server | Endpoint | What it provides | Access |
|---|---|---|---|
| Espressif Documentation | `https://mcp.espressif.com/docs` | One tool, `search_espressif_sources(query, language)`. It runs semantic retrieval (EN/ZH) and returns text fragments with source URLs. The index is the same one the docs chatbot uses: datasheets, TRMs, hardware design guidelines, the **latest** ESP-IDF Programming Guide, PCNs, **advisories**, certificates and blog posts. It excludes code repositories, GitHub issues, forums and older ESP-IDF versions. | Remote. Login with GitHub or WeChat. Limits are 40 requests/h and 200/day per user, and it is not meant for CI or batch use. |
| ESP-IDF Tools | local, `idf.py mcp-server` (stdio, IDF >= 6.0, EIM `mcp` feature) | Tools `set_target`, `build_project`, `flash_project`, `clean_project`. Resources `project://config`, `project://status`, `project://devices`. | Local, no auth. |
| ESP Component Registry | `https://components.espressif.com/mcp` | Search over components and examples, plus metadata (versions, dependencies, doc links). | Remote. |
| Espressif Engineering | `https://ts-mcp.espressif.com/mcp` | A catalog of curated "Skills": environment setup, chip selection, Wi-Fi/BLE troubleshooting, **security troubleshooting**, storage, and schematic/PCB review. It is meant to be paired with the Docs server. | Remote. Login with GitHub or WeChat. |
| ESP Pilot | `https://mcp.esp-pilot.espressif.com/mcp` | ADF/GMF audio, Board Manager skills. | Remote. |
| ESP-VISION | `https://mcp.vision.espressif.com` | Vision API/docs/examples. **ESP32-P4/S3 only.** | Remote. |
| RainMaker | `https://mcp.rainmaker.espressif.com/api/mcp` | Cloud device control. | Remote, account needed. |

Separately, the esp-iot-solution "MCP" page documents `mcp-c-sdk`. This is an **on-device** MCP server/client library over HTTP/JSON-RPC, not a knowledge server. It lists ESP32, C2, C3, C6 and S3 as supported, with no C5.

Licensing and terms: none of these pages links a ToS or a data-use policy. They show only copyright footers. The Docs blog says only an anonymised account ID is stored, for rate limiting. Nothing is said about logging or retaining the query text. The Engineering FAQ says its requests do not include your code, logs or schematics.

### C5 coverage, checked against what the pages say

- No server is **C5-specific**, and none lists supported chips except ESP-VISION (P4/S3) and mcp-c-sdk (no C5).
- The **Docs server is generic**, and its declared sources include the documents that do exist for the C5: the ESP-IDF guide for `esp32c5` (including the ESP-TEE pages), the C5 datasheet/TRM, C5 errata (for example HUK-576, ECC-833, FLASH-938) and advisories AR2026-001/AR2026-006. So the claim that "there is nothing for the C5" holds for dedicated tooling but **probably not for docs search**. This is unverified, because confirming it needs an authenticated query.
- Limitations for us: it indexes **latest** ESP-IDF docs, not our pinned release/v6.1, and it has **no source code**. Kconfig/eFuse tables, `soc_caps.h` and ESP-TEE internals are the exact gaps we had to dig through, and none of these servers covers them.

## 2. Usefulness for panicor now

- **Docs MCP**: moderately useful for quick lookups in TRM/errata/advisory prose, for example "XTS-AES pseudo-round C5" or "ECDSA secure boot C5". Answers come as fragments with URLs that must be checked against the PDF.
- **Engineering MCP**: its security troubleshooting is generic and of low value for our depth (TEE + SB v2 + FE on rev v1.0/v1.2).
- **Tools MCP**: `secure.sh` and our build already cover it, and an agent-driven `flash_project` on a secured board is a risk. Not recommended.
- **Privacy**: every query text leaves the machine. Queries reveal the chip, our security architecture, which advisories we worry about, and partition/eFuse choices. Each query is linked to a GitHub/WeChat identity. Keep queries generic, never paste code, keys, eFuse dumps or KB content, and treat the service as "public search engine" level.

## 3. Own local MCP server for the C5

**Data sources (all local, pinned)**
- ESP-IDF checkout at the commit in `firmware/idf-version`: `docs/en` (RST, `esp32c5`-filtered via `.. only::`), `components/soc/esp32c5/include/soc/*` (`soc_caps.h`, `*_reg.h`, `*_struct.h`), `components/efuse/esp32c5/esp_efuse_table.csv`, all `Kconfig*`/`sdkconfig.rename`, `components/esp_tee/**`, `components/bootloader_support`.
- C5 datasheet, TRM and errata. Errata is also available as HTML/RST (esp-chip-errata), which is easier to parse than the PDF.
- Advisory PDFs (AR2026-001, AR2026-006, ...) in a manually curated list.
- `docs/ESP32-C5-TEE-KB.md`, `docs/hardening.md`, `docs/c5-release.md`.

**Techniques**
- SQLite FTS5 (Python stdlib `sqlite3`) over chunked docs and code, plus `ripgrep` for live code search.
- Structured parsers: eFuse CSV to field/block/bit/offset; Kconfig via `kconfiglib` (already an IDF dependency) to type/default/depends/help; `soc_caps.h` via `#define` regex; register headers to address/field/mask.
- PDF extraction with `pdftotext -layout` (poppler) and section splitting by headings. TRM tables need manual review.
- Embeddings are optional and not needed for the MVP, because FTS5 + BM25 with exact identifiers suits register and eFuse names better.

**Interface**: an MCP **stdio** server built with the official Python `mcp` SDK (one library) or a hand-written JSON-RPC over stdio (stdlib only, ~300 LOC). Use **tools** for queries and **resources** for whole documents (`idf://docs/esp32c5/security/tee`, `kb://tee`). Every answer returns the source path, the line and the IDF commit, so answers stay checkable.

**Tool list**
- `efuse_field(name)` returns block, bit range, write/read-protect bits and a description.
- `kconfig(option)` returns type, default, depends/select, help and the file.
- `soc_caps(chip="esp32c5", pattern)` returns matching `SOC_*` defines.
- `register(name)` returns address, fields and reset value from the headers.
- `search_docs(query, scope=idf|trm|datasheet|kb)` runs a BM25 search and returns snippets with sources.
- `search_code(symbol, path_glob)` uses rg/ctags over the pinned IDF.
- `errata(chip, rev)` returns the items affecting a revision, with workaround and IDF fix.
- `advisory(id)` returns the summary, affected chips/revisions, mitigation and status.
- `idf_info()` returns the pinned commit and index build time, so staleness is visible.

**Effort**
- MVP (eFuse, Kconfig, soc_caps, FTS over docs/code/KB, stdio): **2–3 days**.
- Solid version (TRM/datasheet extraction and cleanup, register lookup, structured errata/advisories, tests against known answers, rebuild script): **6–10 days**.

**Maintenance**: rebuild the index whenever `firmware/idf-version` changes, with a script that the existing IDF pin check can trigger. PDFs and advisories need manual drops and re-extraction, roughly 1 hour per new document.

**Risks**
- Stale or incorrect answers: OCR/table loss in TRM extraction, and RST `.. only::` misfiltering. Mitigate by always returning the source location and preferring code/CSV over prose.
- Licensing: Espressif PDFs are copyrighted, with no redistribution grant. Keep them and the derived index **gitignored** and local, and publish only the server code. ESP-IDF itself is Apache-2.0, so indexing it is fine.
- Low risk otherwise: an offline server does not leak anything.

**Recommendation**: build the local MVP. eFuse/Kconfig/soc_caps/TEE source lookups at the pinned commit are where we lost time. Optionally add the Espressif Docs MCP for generic, non-sensitive prose questions.

## Sources

- https://mcp.espressif.com/
- https://developer.espressif.com/blog/2026/04/doc-mcp-server/
- https://developer.espressif.com/blog/2026/04/esp-idf-tools-mcp-server/
- https://ts-mcp.espressif.com/ and https://ts-mcp.espressif.com/connect
- https://docs.espressif.com/projects/esp-iot-solution/en/latest/ai/mcp.html
- https://docs.espressif.com/projects/esp-idf/en/latest/esp32c5/security/tee/index.html
- https://docs.espressif.com/projects/esp-chip-errata/en/latest/esp32c5/02-errata-summary/index.html
- https://www.espressif.com/en/support/documents/advisories
