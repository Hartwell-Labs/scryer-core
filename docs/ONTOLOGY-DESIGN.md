# SCRYER ONTOLOGY — KSC decision-layer design

**Version:** 0.1 (design) · 2026-09-29 · Hartwell Labs
**Pattern:** Palantir Ontology (Gotham/Foundry) — adapted to the Polish KSC/NIS2
market and a one-person team + AI scale.
**Overriding principle:** own your stack — deterministic core, auditable, no
cloud, signed manifests.

---

## 1. What Palantir is and what we copy (and what we do not)

Palantir is **not** a database and **not** BI. It is an operational layer:

| Palantir element | What it does | Scryer equivalent |
|---|---|---|
| **Objects + Links** (semantics) | data from many sources maps to real entities and relations: `Person—works_at→Company—won→Contract` | `Entity`, `Person`, `Domain`, `Tender`, `Interaction` + the same relations |
| **Actions** (kinetics) | governed writes/decisions with a full audit: "schedule inspection", "block account" | `send_email` (already present), `mark_suppressed`, `create_lead_from_tender`, `schedule_pilot` |
| **Dynamic security** | who sees what | later concern (1 user + agent role) |
| **Foundry pipelines** | ETL from any source to objects | ZOZ/TERYT harvester + BZP fetcher (partly done) |
| **AIP** | LLM operating on the ontology | our agentic workflow (Freebuff) ON THE OPEN ontology |

**We do not copy:** the platform (click-heavy, million-dollar deployment), the
black box, the cloud. Our core: **one SQLite file = the whole ontology,
CSV/JSONL in/out, everything with sha256 manifests.** We sell what Palantir
will not do: free for micro and small enterprises / self-hosted / air-gap —
exactly where KSC hurts.

## 2. Objects (semantic layer) — schema v1

```
Entity    {id, name, nip, regon, sector(health/water/energy/admin/...),
           province, city, pop, ksc_status(unknown/registered/vital),
           tier_score, sources[rpwdl2, TERYT, BZP, manual]}
Domain    {id, name, mx, spf, dmarc, nxdomain, findings[], audit_ts}
Person    {id, full_name?, role(secretariat/IT/CISO/CEO), email,
           phone?, verified(channel)}
Tender    {id, title, buyer→Entity, cpv, deadline, url,
           match_score, match_reasons[], status(new/answered/offer)}
Interaction {id, type(email_sent/email_recv/call/reply), ts, direction,
           person→Person, entity→Entity, subject, body_ref(outbox.jsonl),
           result(answered/none/optout/pilot)}
Note      {id, content, entity→Entity, ts}          (free-form for conversations)
Trace     {id, ts, person, source, title, url, snippet, domain}  (public OSINT traces)
```

**Links:**
- `Domain —belongs_to→ Entity` (1..n: an entity can have several domains)
- `Person —represents→ Entity`
- `Tender —concerns→ Entity` (buyer)
- `Interaction —concerns→ Entity` + `—with→ Person`
- Provenance: every object carries `sources[]` (which harvester/row) — audit
  trail from junk to email.

## 3. Action layer (kinetics) — every write = an audit row

| Action | Gates (mandatory) | Audit |
|---|---|---|
| `send_campaign_email` | suppression list, MX check, daily limit, SCRYER_CONFIRM | JSONL + Interaction in the ontology |
| `mark_suppressed` | reason required | JSONL |
| `create_lead_from_tender` | match_score >= 8, no duplicate | manifest |
| `log_interaction` | — | JSONL |
| `generate_brief` | — | file + sha256 |

Difference from today: actions are written **into the graph**, not only into
logs — so "who received an email" is a query, not grep.

## 4. Decision queries (v1 target)

Examples that must work from the command line (English first; Polish aliases
also work):

```
# HOT leads without DMARC and with an active IT tender:
scryer-core ask "entities[tier=HOT] -domains[dmarc=none] -tenders[cpv=72*]"

# All interactions with ZWiK Szczecin (timeline):
scryer-core ask "interactions[search='zwik.szczecin']"

# Water utilities with pop>100k that we have not emailed in 30 days:
scryer-core ask "entities[sector=water,pop>100000] !interactions[email_sent,since=30d]"

# Public traces of a person:
scryer-core ask 'person "Jan Kowalski"'
```

Implementation: a small parser → SQL query on SQLite. The assistant core hands
the same queries to an LLM in two forms (intent → deterministic query →
result). **The LLM never writes directly — only through actions.**

## 5. Migration from the current state (no big bang)

| Step | What | Status |
|---|---|---|
| v0.4 | `store_v2`: SQLite (entities/domains/people/tenders/interactions) + import from existing JSONL/seeds; scoring unchanged | done |
| v0.5 | actions write Interactions into the graph; suppression read from the graph | done |
| v0.6 | BZP fetcher (e-Zamówienia API) → Tenders + `create_lead_from_tender` | scoring module READY (bzp.rs), live sync done |
| v0.7 | `ask` — query parser + decision reports (dQuery, english-first) | done |
| v1.0 | per-export manifests, air-gap mode (file sync), "Ontology as a product card" document | vision |

## 6. Why this wins (thesis)

Palantir sells **decisions, not data**. In the KSC market we have data nobody
else connects: healthcare registry + TERYT + BZP + passive DNS audit + our own
email history. The ontology turns it from a "mailing list" into a **decision
system**: which entity, why now, through which channel, with what result — with
a full audit (KSC is a market that buys from a company that keeps its own
discipline). That is the story for grants (NLnet/OpenSats): *deterministic,
auditable, air-gapped intelligence layer for critical-infrastructure outreach
and risk assessment*.

## 7. Open questions
1. SQLite vs plain JSONL-per-object (SQLite: queries, JSONL: zero dependencies).
   Recommendation: SQLite, because of v0.7 queries.
2. Should Tender have a relation to a Person (tender contact person)? Yes,
   optionally.
3. Entity dedupe across sources (NIP = primary key, fallback name+city).
