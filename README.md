# Scryer — Hartwell Labs

**Lead intelligence & external attack surface** — silnik, który zamienia publiczne
dane (BIP, BZP, DNS) w ranking leadów z amunicją personalizacyjną i gotowymi
briefami mailowymi.

> Talus patrzy do środka hosta. **Scryer patrzy na Twoją ekspozycję zewnętrzną.**

**Strona produktu:** [hartwell-labs.pl/scryer-core](https://hartwell-labs.pl/scryer-core/)

## Zasady

1. **Code over claims** — 103 testy jednostkowe, parser DNS testowany na
   zamrożonych bajtach (frozen fixtures) z prawdziwych odpowiedzi.
2. **Pasywnie domyślnie** — tylko publiczny DNS (równoważne zwykłemu
   resolverowi) i dane publiczne. Aktywny skan osób trzecich = nigdy bez
   jawnej autoryzacji.
3. **Own your stack** — własny minimalny klient DNS (`dnsmini`), zero
   zależności sieciowych; rdzeń deterministyczny, output podpisywany
   manifestem sha256 (audit-ready).
4. **Dual licence** — Scryer jest open source na licencji MIT ([`LICENSE`](LICENSE)),
   albo na [`LICENSE.commercial`](LICENSE.commercial), jeśli chcesz wbudować go
   w produkt lub świadczyć usługę. Do wersji komercyjnej: contact@hartwell-labs.pl

## Pipeline

```
LOAD (JSON: seed/BIP/BZP) → VALIDATE → DEDUPE → SCORE → ENRICH (pasywny DNS-audit)
→ RANK → CSV (Brevo) + BRIEFS (.md) + SNAPSHOT (JSON, sha256)
```

## Użycie

```bash
# ranking + CSV pod Brevo:
SCRYER_OUT=brevo-import.csv scryer-core score seed/leads-demo.json

# ten sam ranking z pełnym rozbiciem punktów i manifestem sha256:
SCRYER_OUT=ranking.json scryer-core score seed/leads-demo.json --json

# snapshot JSON + briefy .md per lead (z pasywnym DNS-auditem):
scryer-core briefs seed/leads-demo.json briefs/

# szybki, równoległy audyt higieny poczty (MX/NS/SPF/DMARC/A) → JSON:
SCRYER_OUT=dns-audit.json scryer-core audit seed/leads-demo.json

# serwer DNS i liczba workerów (default 1.1.1.1, 8):
SCRYER_DNS=9.9.9.9 SCRYER_DNS_WORKERS=16 scryer-core briefs seed/leads-demo.json briefs/

# wersja silnika:
scryer-core version

# import danych do lokalnej ontologii (SQLite) — leady albo ogłoszenia BZP:
scryer-core import seed/leads-demo.json
scryer-core import bzp-ogloszenia.json
scryer-core score-db

# żywy konektor BZP (publiczne API e-Zamówienia, bez klucza):
scryer-core sync-bzp --days 7 --limit 300 --min-score 8

# żywy konektor BIP (centralny rejestr gov.pl: XML w ZIP → podmioty KSC):
scryer-core sync-bip --limit 500            # zdrowie/woda/energia/transport/admin/edukacja
scryer-core sync-bip --filter szpital --limit 50
scryer-core sync-bip --all --limit 2000

# integracja z Talusem (alerty EDR JSON/JSONL; link po domenie/hoscie i scoring):
scryer-core talus talus-alerts.jsonl
scryer-core score-db

# akcje analityka (zapis z audytem) i eksport dowodowy JSONL + sha256:
scryer-core note 1 "Spotkanie: omówić pilota KSC w Q1"
scryer-core ask 'notatki[tresc~pilota]'
scryer-core export audit-export/

# scoring przetargów BZP → CSV + zapis do lokalnej ontologii (widok Przetargi w TUI):
scryer-core tenders bzp-ogloszenia.json

# terminalowy dashboard (TUI) na lokalnej bazie:
scryer-core tui

# podgląd jednej klatki jako tekst (bez terminala, np. w CI):
scryer-core tui --dump --view pulpit --size 136x44

# wyszukiwanie w internecie (DuckDuckGo, bez klucza; opcjonalnie SCRYER_SEARCH_KEY):
# wyniki → unikalne domeny → DNS (MX/DMARC) + audyt WWW → zapis do ontologii
scryer-core web "wodociagi szczecin"
scryer-core ask "internet zwik szczecin"
scryer-core search --web "szpital krakow"

# publiczne ślady osoby (imię i nazwisko): wyszukiwarka (DDG, zapasowo Bing)
# + snippety/linki + lokalne wpisy → tabela slad (dedupe, źródła publiczne):
scryer-core person "Jan Kowalski"
scryer-core ask 'person "Jan Kowalski"'
scryer-core ask 'traces[person="Jan Kowalski"] limit 20'

# wyszukiwanie globalne w lokalnej bazie (podmioty, domeny, osoby, przetargi,
# interakcje, notatki, sygnały; bez polskich znaków — "paczkow" = "Paczków"):
scryer-core search paczkow

# dQuery (english-first; polskie nazwy działają jako aliasy):
# obiekty: entities, domains, persons, tenders, interactions, notes, signals, traces
# filtry EN: search, sector, city, province, name, population, role, phone, buyer,
#            title, status, content, author, reasons, person, domain, since, limit
scryer-core ask 'entities[tier=HOT] domains[dmarc=none] limit 20'
scryer-core ask 'persons[search=zwik] entities[sector=wodociagi]'
scryer-core ask 'tenders[cpv=72*,status=nowy] limit 20'
scryer-core ask 'traces[person="Jan Kowalski"] limit 20'
# polskie aliasy nadal działają:
scryer-core ask 'podmioty[tier=HOT] domeny[dmarc=brak] limit 20'
scryer-core ask 'podmioty[szukaj="zwik police"] limit 10'

# opcjonalne API HTTP (domyślnie 127.0.0.1:8787; dashboard jest w TUI):
SCRYER_DB=seed/scryer.db scryer-core serve
# GET /api/search?q=paczkow — wyniki pogrupowane po obiektach

# auth na API — OBOWIĄZKOWE przy wystawianiu poza localhost (SCRYER_HOST=0.0.0.0):
SCRYER_TOKEN="$(openssl rand -hex 32)" SCRYER_DB=seed/scryer.db scryer-core serve
# API: Authorization: Bearer <token>
```

## Dashboard TUI (terminal)

Aby obejrzeć dane bez przeglądarki, uruchom `scryer-core tui` — czyta wyłącznie
lokalny plik SQLite (`SCRYER_DB`, domyślnie `~/.local/share/scryer/session.db`).

- **Pulpit** — KPI (podmioty, ekspozycja DMARC, maile, przetargi), rozkład
tierów, sektory, podatność HOT bez DMARC, top leady i oś zdarzeń.
- **Podmioty / Domeny / Przetargi / Interakcje** — listy z wyszukiwaniem (`/`),
filtrami (`t`, `d`, `f`), sortowaniem (`s`) i panelem szczegółów (`Enter`).
- **Graf** — mosty grafu i huby wspólnej infrastruktury (MX/NS/IP).
- **Zapytanie** (`:`) — język dQuery (english-first: `entities[tier=HOT] domains[dmarc=none] limit 20`);
  obiekty: entities, domains, persons, tenders, interactions, notes, signals, traces
  (polskie aliasy: podmioty, domeny, osoby, przetargi, interakcje, notatki, sygnały, ślady);
  filtr `search=`/`szukaj=` działa pełnotekstowo, także bez polskich znaków.
- **Publiczne ślady osoby** — w widoku Zapytanie wpisz `person Jan Kowalski` i naciśnij
  `Enter`: szuka w otwartych źródłach (DDG, zapasowo Bing), zbiera linki i snippety,
  dopasowuje lokalne wpisy i zapisuje wszystko w tabeli `slad` (dedupe po URL).
  Źródła są wyłącznie publiczne; bez danych prywatnych.
- **Internet w TUI** — w widoku Zapytanie wpisz `internet <fraza>` (albo `web <fraza>`)
  i naciśnij `Enter`: szuka w DuckDuckGo, sprawdza DNS/WWW znalezionych domen,
  zapisuje je do bazy i wyświetla listę. Klawisz `i` otwiera widok z gotowym prefiksem.

Klawisze: `1`–`7` lub `Tab` — widoki, `↑↓`/`j k` — wybór, `Enter` — szczegóły,
`/` — szukaj, `i` — internet, `t`/`d`/`f`/`s` — filtry/sort, `c` — czyść, `:` — dQuery,
`r` — odśwież, `?` — pomoc, `q` lub `Ctrl+C` — wyjście.

Baza ma indeksy pod zapytania i dashboard (`podmiot_id`, `tier_score`, `ts`,
`match_score`, `deadline`) oraz `PRAGMA synchronous=NORMAL`, `temp_store=MEMORY`
i cache 16 MB — listy i graf ładują się jednym przejściem po lokalnym pliku.

## Scoring (przezroczysty, audit-ready)

| Sygnał | Punkty |
|---|---|
| Sektor: zdrowie / wodociągi / energetyka (KSC USK) | 9–10 |
| Sektor: medtech / admin / inne | 3–7 |
| Hook: KSC samorejestracja ≤7 dni | +5 |
| Hook: aktywny przetarg (BZP) | +4 |
| Hook: KSC >7 dni / NIS2 / CeZ | +2–3 |
| Email zweryfikowany | +3 |
| Alert Talus EDR na hoście podmiotu (score ≥65 / inny) | +4 / +2 |

Tiere: **HOT** ≥15 (1. fala), **WARM** 10–14 (2. fala), **COLD** <10 (nurture).

Każdy wynik ma **rozbicie punktów** (`score_breakdown`): sektor, konkretny hook,
weryfikacja e-maila, typ instytucji, region pilotażu i kara za freemail. To samo
rozbicie trafia do eksportu JSON i do briefu — zero czarnej skrzynki.

## DNS-audit (pasywny, bez skanowania)

Dla każdej domeny leadu: MX + NS + SPF + DMARC + A. Audyt liczy **higienę
0–100** i poziom ryzyka (`critical/high/medium/low`), a znaleziska typu
„brak DMARC — spoofing trywialny" trafiają wprost do briefu (personalizacja
1:1, zero cold-genericu). Domeny są deduplikowane i sprawdzane równolegle
(`SCRYER_DNS_WORKERS`, domyślnie 8), więc 100 leadów nie oznacza 100×7 timeoutów.

CSV jest cytowany zgodnie z RFC 4180 i neutralizuje formuły arkusza
(`=`, `+`, `-`, `@`), a JSON zawiera deterministyczny manifest sha256 całego
rankingu — gotowy do audytu i diffowania między runami.

## Architektura

```
src/
├── model.rs    — Lead, Sector (PL+EN parsing), Hook, scoring
├── score.rs    — validate, dedupe, rank, CSV, manifest sha256
├── dnsmini.rs  — własny klient DNS (UDP) + parser (compression pointers, fuzz-resistant)
├── enrich.rs   — pasywne wzbogacanie (alias na store::audit_all)
├── export.rs   — DnsAudit, briefy markdown, snapshot JSON
├── store.rs    — audit_domain/audit_all, trwałość JSON
├── bip.rs      — konektor rejestru BIP (ZIP/XML gov.pl, klasyfikacja sektorów KSC)
├── bzp.rs      — konektor API BZP + scoring przetargów pod Talus
├── talus.rs    — integracja z Talus EDR (alerty JSON/JSONL → sygnały + link)
├── ontology.rs — ontologia SQLite (schemat, indeksy, import leadów/BZP/BIP, notatki, sygnały, ślady osób, eksport JSONL + sha256, recon)
├── query.rs    — dQuery: język zapytań decyzyjnych + wyszukiwanie globalne
├── graphx.rs   — analityka grafu (mosty, komponenty, huby infrastruktury)
├── tui.rs      — terminalowy dashboard (Canvas → ANSI, crossterm)
├── server.rs   — API HTTP (axum) na lokalnej bazie
└── report.rs   — raport konsolowy
```

## Warstwa intelligence

Benchmark: Palantir Ontology (obiekty + linki + akcje + audyt), OpenCTI/Maltego
(provenance, praca analityka, dowody) i ASM (inwentarz ekspozycji, ryzyko).

| Warstwa | Co jest w Scryerze |
|---|---|
| **Dane** | podmiot, domena, osoba, przetarg, interakcja, wskaźnik infrastruktury, notatka, sygnał (Talus), ślad osoby (OSINT); źródła (`zrodla`, `audyt`) |
| **Logika** | scoring z rozbiciem punktów, dQuery, NL `ask`, scoring BZP pod Talus, graf (mosty, huby, ścieżki) |
| **Kinetyka** | notatki analityka (CLI/API, zawsze z audytem), suppression w `send`, akta interakcji |
| **Dowody** | eksport JSONL wszystkich tabel + `manifest.json` i `manifest.sha256` do weryfikacji |
| **Źródła** | BZP API (e-Zamówienia), BIP (rejestr gov.pl), Talus EDR (JSON/API), pasywny DNS (SPF/DMARC/MX/NS/IP), RDAP, crt.sh, WWW, JSON import |

BZP: `sync-bzp` pobiera ogłoszenia o zamówieniu z publicznego API
`ezamowienia.gov.pl/mo-board/api/v1/notice` (paginacja `SearchAfter`,
throttling pod limit 30 zapytań/min), liczy scoring i zapisuje przetargi oraz
podmioty zamawiające (score ≥ `--min-score`) do lokalnej bazy.

## Analityka powiązań (link analysis)

Graf ontologii (podmiot↔domena↔osoba + **hub-y wspólnej infrastruktury**)
z pełną analizą: komponenty spójności, mosty (single points of failure),
najkrótsze ścieżki, wspólni sąsiedzi.

**Inferencja ukrytych relacji:** jeśli dwie organizacje mają ten sam MX/NS/IP
(pasywny DNS, zero skanowania) — graf łączy je hubem `i:mx:…` / `i:ns:…` / `i:ip:…`.
"Ci dwi grają z tym samym dostawcą" — widoczne od razu, bez żadnego LLM.

```
scryer-core tui   # widok Graf: mosty (⚠) + huby infrastruktury; Pulpit: oś zdarzeń
GET /api/graph/stats     # skala, spójność, kruchość, liczba hubów
GET /api/graph/bridges   # krawędzie krytyczne
GET /api/graph/path?from=p:1&to=d:7
GET /api/timeline?limit=300   # interakcje + audyt jednym strumieniem
GET /api/search?q=fraza&limit=20   # pełnotekstowo: wszystkie obiekty, w tym notatki i sygnały
GET /api/sygnaly?limit=100         # sygnały (Talus) z linkiem do podmiotu
POST /api/talus/events             # webhook: alerty Talus JSON → sygnały + audyt
```

## Mapa drogowa

- [x] MVP: pipeline scoring + CSV Brevo
- [x] Pasywny DNS-audit + briefy
- [x] Graf powiązań (org↔domena↔osoba + wspólne MX/NS/IP) + timeline
- [x] v0.2: wyjaśnialny scoring, CSV/JSON audit-ready, równoległy DNS-audit,
      higiena/ryzyko domeny, `/api/health` i `/api/version`
- [x] Dashboard TUI na lokalnej bazie (zastąpił konsolę HTML) + indeksy SQLite
- [x] Konektor BZP (publiczne API e-Zamówienia → przetargi + podmioty)
- [x] Konektor BIP (centralny eksport XML gov.pl → podmioty, kontakty, domeny KSC; opcjonalnie harvest stron BIP per organizacja pozostaje rozszerzeniem)
- [x] Integracja z Talusem (alerty JSON/JSONL → sygnały, link po domenie/hoscie, bonus w scoringu, API `/api/talus/events`)
- [x] Notatki analityka (CLI/API + audyt + dQuery/search) i eksport dowodowy JSONL + sha256

---
*Hartwell Labs — visibility is defense you can't protect what you can't see.*
