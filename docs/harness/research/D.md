# D. Context across capture, recall and service closure

Checked 2027-01-01. High confidence in published dates and documented controls. No live accounts, devices or exports tested. The implementation and tests below are proposals. No user anecdotes or research results underpin the product claims.

## Product evidence

- **Rewind.** The [Limitless announcement and FAQ, 2025-12-05](https://www.limitless.ai/?075f0a22_page=1%2C2%2C1%2C2%2C1%2C3%2C2) says the updated app disabled screen and audio capture on December 19. A request to recover yesterday's screen needs evidence of capture coverage. The notice does not establish what remains readable on each installation.
- **Limitless.** The same FAQ ended new Pendant sales on December 5. Desktop and web recording stopped separately from access to earlier meetings. Existing Pendant support and meeting access were promised through 2026. Both remain unconfirmed for 2027. South Korea and other excluded regions lost service December 5, with downloads until December 19 before planned account deletion. [ETNews, Korean, 2025-12-12](https://www.etnews.com/20251212000009) independently reported the Meta acquisition. Actual deletion was not verified.
- **Omi.** [Help center, checked 2027-01-01](https://help.omi.me/en/articles/13153612-conversations-memories-and-chats) documents cloud conversations with transcripts, summaries and detected tasks. It extracts facts such as commitments into searchable memories. This can help someone reconstruct client decisions across calls. Speaker accuracy and whether deleting a conversation removes every derived fact remain unknown.
- **Mem.** [Shutdown notice, checked 2027-01-01](https://help.mem.ai/) sets read-only access from 2026-12-18 and shutdown on 2027-01-15. Reading and export remain scheduled until closure. Treat vague-query recall on that page as marketing. The [migration guide, checked 2027-01-01](https://help.mem.ai/migration/notion) describes direct transfer to a selected Notion page or ZIP import, with voice options and collection indexes. Neither route proves full fidelity.

## Proposed Rust interfaces and acceptance tests

| Scenario and value | State and interface | Observable test |
|---|---|---|
| Answer a timeline question without inventing missing activity | A source adapter reports capture, read, export and delete separately by account, region and effective time. Record coverage intervals and gaps. | Replay a capture cutoff with one older accessible meeting. Return its citation and flag the uncovered interval. After the support horizon report unknown availability until refreshed. |
| Recover a corrected commitment without assigning work to the wrong person | Store tenant, source revision, speaker attribution, time span and evidence links on each extracted claim. Retrieval checks current access and returns supporting spans. Keep proposed tasks separate from execution. | Two clients share a name. Correct Friday to Monday in one transcript. Only Monday appears as current for that client, with the corrected source. No task is sent. |
| Honor erasure after delayed processing | Track dependencies across summaries, indexes and caches. A deletion marker rejects stale writes. Track external deletion receipts separately. | Delete a call during extraction, then deliver the old result twice. Search and chat expose no deleted evidence. An independently supported fact keeps only its surviving citation. A timed-out remote deletion remains pending. |
| Preserve notes when a provider closes | Export a versioned manifest with stable IDs, collection links, attachment checksums, voice choices and per-item outcomes. Resume by destination and item ID. | Interrupt after a destination accepted a note. Resume and reimport into an empty store. Verify one note, both collection memberships and readable attachments against the fixture. Report missing audio separately from deliberately excluded audio. |

Prioritize source permissions and evidence links before automated task creation. They determine which answers can survive correction, revocation and migration. Confidence in this ordering is moderate until tested against real provider exports.

Firecrawl failed DNS resolution for [Limitless](https://www.limitless.ai/). The built-in web search supplied the indexed official FAQ linked above. Firecrawl read the other cited pages.
