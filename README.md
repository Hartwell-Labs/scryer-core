# Scryer — Hartwell Labs

**Lead intelligence & external attack surface** — an engine that turns public
data (BIP, BZP, DNS) into a ranked lead list with personalisation hooks and
ready-to-send email briefs.

> Talus looks inside the host. **Scryer looks at your external exposure.**

**Product page:** [hartwell-labs.pl/scryer-core](https://hartwell-labs.pl/scryer-core/)

## Principles

1. **Code over claims** — 103 unit tests, DNS parser tested on frozen
   fixtures taken from real responses.
2. **Passive by default** — public DNS only (same as a regular resolver) and
   public data. Active scanning of third parties = never without explicit
   authorisation.
3. **Own your stack** — our own minimal DNS client (`dnsmini`), no network
   dependencies; deterministic core, output signed with a sha256 manifest
   (audit-ready).
4. **Dual licence** — Scryer is open source under MIT ([`LICENSE`](LICENSE)),
   or under [`LICENSE.commercial`](LICENSE.commercial) if you want to embed it
   in a product or provide a service. Commercial enquiries:
   contact@hartwell-labs.pl

## Pipeline

```
LOAD (JSON: seed/BIP/BZP) → VALIDATE → DEDUPE → SCORE → ENRICH (passive DNS audit)
→ RANK → CSV (Brevo) + BRIEFS (.md) + SNAPSHOT (JSON, sha256)
```

## Usage

```bash
# ranking + CSV for Brevo:
SCRYER_OUT=brevo-import.csv scryer-core score seed/leads-demo.json

# same ranking with the full score breakdown and sha256 manifest:
SCRYER_OUT=ranking.json scryer-core score seed/leads-demo.json --json

# JSON snapshot + .md briefs per lead (with passive DNS audit):
scryer-core briefs seed/leads-demo.json briefs/

# fast parallel email hygiene audit (MX/NS/SPF/DMARC/A) → JSON:
SCRYER_OUT=dns-audit.json scryer-core audit seed/leads-demo.json

# DNS server and worker count (default 1.1.1.1, 8):
SCRYER_DNS=9.9.9.9 SCRYER_DNS_WORKERS=16 scryer-core briefs seed/leads-demo.json briefs/

# engine version:
scryer-core version

# import data into the local ontology (SQLite) — leads or BZP notices:
scryer-core import seed/leads-demo.json
scryer-core import bzp-notices.json
scryer-core score-db

# live BZP connector (public e-Zamówienia API, no key):
scryer-core sync-bzp --days 7 --limit 300 --min-score 8

# live BIP connector (gov.pl central registry: XML in ZIP → KSC entities):
scryer-core sync-bip --limit 500            # health/water/energy/transport/admin/education
scryer-core sync-bip --filter hospital --limit 50
scryer-core sync-bip --all --limit 2000

# Talus integration (EDR alerts JSON/JSONL; link by domain/host and scoring):
scryer-core talus talus-alerts.jsonl
scryer-core score-db

# analyst actions (audited) and evidence export JSONL + sha256:
scryer-core note 1 "Meeting: discuss the KSC pilot in Q1"
scryer-core ask 'notes[content~pilot]'
scryer-core export audit-export/

# BZP tender scoring → CSV + save to local ontology (Tenders view in TUI):
scryer-core tenders bzp-notices.json

# terminal dashboard (TUI) on the local database:
scryer-core tui

# single text frame preview (no terminal, e.g. in CI):
scryer-core tui --dump --view dashboard --size 136x44

# internet search (DuckDuckGo, fallback Bing, no key; optional SCRYER_SEARCH_KEY):
# results → unique domains → DNS (MX/DMARC) + WWW audit → save to ontology
scryer-core web "water utilities szczecin"
scryer-core ask "internet zwik szczecin"
scryer-core search --web "hospital krakow"

# public traces of a person (first and last name): web search (DDG, Bing fallback)
# + snippets/links + local records → slad table (dedupe, public sources):
scryer-core person "Jan Kowalski"
scryer-core ask 'person "Jan Kowalski"'
scryer-core ask 'traces[person="Jan Kowalski"] limit 20'

# global search in the local database (entities, domains, people, tenders,
# interactions, notes, signals; diacritic-insensitive — "paczkow" = "Paczków"):
scryer-core search paczkow

# dQuery (English first; Polish names work as aliases):
# objects: entities, domains, persons, tenders, interactions, notes, signals, traces
# filters: search, sector, city, province, name, population, role, phone, buyer,
#          title, status, content, author, reasons, person, domain, since, limit
scryer-core ask 'entities[tier=HOT] domains[dmarc=none] limit 20'
scryer-core ask 'persons[search=zwik] entities[sector=wodociagi]'
scryer-core ask 'tenders[cpv=72*,status=nowy] limit 20'
scryer-core ask 'traces[person="Jan Kowalski"] limit 20'
# Polish aliases still work:
scryer-core ask 'podmioty[tier=HOT] domeny[dmarc=brak] limit 20'
scryer-core ask 'podmioty[szukaj="zwik police"] limit 10'

# optional HTTP API (default 127.0.0.1:8787; the dashboard is in the TUI):
SCRYER_DB=seed/scryer.db scryer-core serve
# GET /api/search?q=paczkow — results grouped by object type

# API auth — REQUIRED when exposing beyond localhost (SCRYER_HOST=0.0.0.0):
SCRYER_TOKEN="$(openssl rand -hex 32)" SCRYER_DB=seed/scryer.db scryer-core serve
# API: Authorization: Bearer <token>
```

## TUI dashboard (terminal)

To view data without a browser, run `scryer-core tui` — it reads only the local
SQLite file (`SCRYER_DB`, default `~/.local/share/scryer/session.db`).

- **Dashboard** — KPIs (entities, DMARC exposure, emails, tenders), tier
  breakdown, sectors, HOT exposure without DMARC, top leads and event axis.
- **Entities / Domains / Tenders / Interactions** — lists with search (`/`),
  filters (`t`, `d`, `f`), sorting (`s`) and a details panel (`Enter`).
- **Graph** — graph bridges and shared-infrastructure hubs (MX/NS/IP).
- **Query** (`:`) — dQuery language (`entities[tier=HOT] domains[dmarc=none] limit 20`);
  objects: entities, domains, persons, tenders, interactions, notes, signals, traces
  (Polish aliases: podmioty, domeny, osoby, przetargi, interakcje, notatki, sygnały, ślady);
  the `search=`/`szukaj=` filter is full-text and diacritic-insensitive.
- **Public traces of a person** — in the Query view type `person Jan Kowalski` and
  press `Enter`: searches open sources (DDG, Bing fallback), collects links and
  snippets, matches local records and saves everything to the `slad` table
  (dedupe by URL). Sources are public only; no private data.
- **Internet in the TUI** — in the Query view type `internet <phrase>` (or
  `web <phrase>`) and press `Enter`: searches DuckDuckGo/Bing, checks DNS/WWW
  for found domains, saves them to the database and shows the list. Key `i`
  opens the view with the prefix ready.

Keys: `1`–`7` or `Tab` — views, `↑↓`/`j k` — select, `Enter` — details,
`/` — search, `i` — internet, `t`/`d`/`f`/`s` — filters/sort, `c` — clear,
`:` — dQuery, `r` — reload, `?` — help, `q` or `Ctrl+C` — quit.

The database has indexes for queries and the dashboard (`podmiot_id`,
`tier_score`, `ts`, `match_score`, `deadline`) plus `PRAGMA synchronous=NORMAL`,
`temp_store=MEMORY` and a 16 MB cache — lists and graph load in one pass over
the local file.

## Scoring (transparent, audit-ready)

| Signal | Points |
|---|---|
| Sector: health / water / energy (KSC vital services) | 9–10 |
| Sector: medtech / admin / other | 3–7 |
| Hook: KSC self-registration ≤7 days | +5 |
| Hook: active tender (BZP) | +4 |
| Hook: KSC >7 days / NIS2 / CeZ | +2–3 |
| Verified email | +3 |
| Talus EDR alert on the entity host (score ≥65 / other) | +4 / +2 |

Tiers: **HOT** ≥15 (wave 1), **WARM** 10–14 (wave 2), **COLD** <10 (nurture).

Every score has a **point breakdown** (`score_breakdown`): sector, specific
hook, email verification, institution type, pilot region and a freemail
penalty. The same breakdown goes into the JSON export and the brief — no black
box.

## DNS audit (passive, no scanning)

For every lead domain: MX + NS + SPF + DMARC + A. The audit computes **hygiene
0–100** and a risk level (`critical/high/medium/low`); findings such as
"no DMARC — spoofing is trivial" go straight into the brief (1:1
personalisation, no cold generic). Domains are deduplicated and checked in
parallel (`SCRYER_DNS_WORKERS`, default 8), so 100 leads do not mean 100×7
timeouts.

CSV follows RFC 4180 quoting and neutralises spreadsheet formulas
(`=`, `+`, `-`, `@`); JSON contains a deterministic sha256 manifest of the
whole ranking — ready for audit and diffing between runs.

## Architecture

```
src/
├── model.rs    — Lead, Sector (PL+EN parsing), Hook, scoring
├── score.rs    — validate, dedupe, rank, CSV, sha256 manifest
├── dnsmini.rs  — own DNS client (UDP) + parser (compression pointers, fuzz-resistant)
├── enrich.rs   — passive enrichment (alias to store::audit_all)
├── export.rs   — DnsAudit, markdown briefs, JSON snapshot
├── store.rs    — audit_domain/audit_all, JSON persistence
├── bip.rs      — BIP registry connector (gov.pl ZIP/XML, KSC sector classification)
├── bzp.rs      — BZP API connector + tender scoring for Talus
├── talus.rs    — Talus EDR integration (JSON/JSONL alerts → signals + link)
├── ontology.rs — SQLite ontology (schema, indexes, lead/BZP/BIP import, notes, signals, person traces, JSONL + sha256 export, recon)
├── intel.rs    — natural-language query engine (PL/EN), internet search, person search
├── discovery.rs — OSINT discovery (DNS, RDAP, crt.sh, WWW, web search, Bing fallback)
├── query.rs    — dQuery: decision query language + global search
├── graphx.rs   — graph analytics (bridges, components, infrastructure hubs)
├── tui.rs      — terminal dashboard (Canvas → ANSI, crossterm)
├── server.rs   — HTTP API (axum) on the local database
└── report.rs   — console report
```

## Intelligence layer

Benchmark: Palantir Ontology (objects + links + actions + audit), OpenCTI/Maltego
(provenance, analyst workflow, evidence) and ASM (exposure inventory, risk).

| Layer | What is in Scryer |
|---|---|
| **Data** | entity, domain, person, tender, interaction, infrastructure indicator, note, signal (Talus), person trace (OSINT); sources (`zrodla`, `audyt`) |
| **Logic** | scoring with point breakdown, dQuery, NL `ask`, BZP scoring for Talus, graph (bridges, hubs, paths) |
| **Kinetics** | analyst notes (CLI/API, always audited), suppression in `send`, interaction records |
| **Evidence** | JSONL export of all tables + `manifest.json` and `manifest.sha256` for verification |
| **Sources** | BZP API (e-Zamówienia), BIP (gov.pl registry), Talus EDR (JSON/API), passive DNS (SPF/DMARC/MX/NS/IP), RDAP, crt.sh, WWW, JSON import |

BZP: `sync-bzp` fetches contract notices from the public API
`ezamowienia.gov.pl/mo-board/api/v1/notice` (`SearchAfter` pagination,
throttling under the 30 requests/min limit), computes the score and saves
tenders and contracting entities (score ≥ `--min-score`) to the local database.

BIP: `sync-bip` downloads the central active-subjects export from gov.pl (ZIP
with `subjects.xml`), classifies sectors, and saves entities, emails, phones
and domains. Talus: `talus` and `POST /api/talus/events` ingest alerts, link
them by host/domain/organisation, deduplicate by hash and add a scoring bonus.

## Link analysis

The ontology graph (entity↔domain↔person + **shared-infrastructure hubs**)
with full analytics: connected components, bridges (single points of failure),
shortest paths, common neighbours.

**Hidden-relation inference:** if two organisations share the same MX/NS/IP
(passive DNS, zero scanning) — the graph links them with an `i:mx:…` /
`i:ns:…` / `i:ip:…` hub. "These two work with the same provider" — visible
immediately, without any LLM.

```
scryer-core tui   # Graph view: bridges (⚠) + infrastructure hubs; Dashboard: event axis
GET /api/graph/stats     # scale, connectivity, fragility, hub count
GET /api/graph/bridges   # critical edges
GET /api/graph/path?from=p:1&to=d:7
GET /api/timeline?limit=300   # interactions + audit in one stream
GET /api/search?q=phrase&limit=20   # full-text: all objects, including notes and signals
GET /api/sygnaly?limit=100         # signals (Talus) with entity link
POST /api/talus/events             # webhook: Talus alerts JSON → signals + audit
```

## Roadmap

- [x] MVP: scoring pipeline + Brevo CSV
- [x] Passive DNS audit + briefs
- [x] Link graph (org↔domain↔person + shared MX/NS/IP) + timeline
- [x] v0.2: explainable scoring, audit-ready CSV/JSON, parallel DNS audit,
      domain hygiene/risk, `/api/health` and `/api/version`
- [x] TUI dashboard on the local database (replaced the HTML console) + SQLite indexes
- [x] BZP connector (public e-Zamówienia API → tenders + entities)
- [x] BIP connector (gov.pl central XML export → entities, contacts, KSC domains; optional per-organisation BIP page harvest remains an extension)
- [x] Talus integration (JSON/JSONL alerts → signals, link by domain/host, scoring bonus, `/api/talus/events` API)
- [x] Analyst notes (CLI/API + audit + dQuery/search) and evidence export JSONL + sha256
- [x] English-first interface, CLI and TUI; `person` public-traces query; Bing fallback for web search

---
*Hartwell Labs — visibility is defense: you can't protect what you can't see.*
