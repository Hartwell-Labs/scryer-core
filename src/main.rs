//! scryer-core — Hartwell Labs Lead Intelligence & External Attack Surface.
//!
//! Binarne CLI na bibliotece scryer_core (moduły: model/score/dnsmini/export/store).
//! Komendy:
//!   score    <leads.json>              — pipeline + CSV pod Brevo (SCRYER_OUT)
//!   briefs   <leads.json> <katalog>    — snapshot JSON + briefy .md per lead (z DNS-auditem)
//!   demo                               — generuje seed demo i odpala score (dla leniwych)

use scryer_core::model::Lead;
use scryer_core::{
    bip, bzp, export, intel, ontology, query, score, send, server, store, talus, tui, viz,
};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("score") if args.len() >= 3 => cmd_score(&args[2], args.iter().any(|a| a == "--json")),
        Some("briefs") if args.len() >= 4 => cmd_briefs(&args[2], &args[3]),
        Some("audit") if args.len() >= 3 => cmd_audit(&args[2]),
        Some("version" | "--version" | "-V") => {
            println!("scryer-core {}", env!("CARGO_PKG_VERSION"))
        }
        Some("send") if args.len() >= 3 => cmd_send(&args[2]),
        Some("tenders") if args.len() >= 3 => cmd_tenders(&args[2]),
        Some("import") if args.len() >= 3 => cmd_import(&args[2..]),
        Some("ask") if args.len() >= 3 => cmd_ask(&args[2]),
        Some("search") if args.len() >= 4 && (args[2] == "--web" || args[2] == "-w") => {
            cmd_web(&args[3..].join(" "))
        }
        Some("search") if args.len() >= 3 => cmd_search(&args[2..].join(" ")),
        Some("web" | "internet") if args.len() >= 3 => cmd_web(&args[2..].join(" ")),
        Some("person" | "osoba") if args.len() >= 3 => cmd_person(&args[2..].join(" ")),
        Some("note") if args.len() >= 4 => cmd_note(&args[2], &args[3..].join(" ")),
        Some("export") if args.len() >= 3 => cmd_export(&args[2]),
        Some("sync-bzp") => cmd_sync_bzp(&args[2..]),
        Some("sync-bip") => cmd_sync_bip(&args[2..]),
        Some("talus") if args.len() >= 3 => cmd_talus(&args[2..]),
        Some("viz") => cmd_viz(),
        Some("tui") => cmd_tui(&args[2..]),
        Some("serve") => cmd_serve(),
        Some("discover") if args.len() >= 3 => cmd_discover(&args[2]),
        Some("score-db") => cmd_score_db(),
        Some("recon-db") => cmd_recon_db(),
        Some("report") => println!("{}", send::report("outbox.jsonl")),
        Some("demo") => cmd_demo(),
        _ => {
            eprintln!("użycie:");
            eprintln!("  scryer-core score <leads.json> [--json]      (SCRYER_OUT=plik.csv|json, SCRYER_DNS=serwer)");
            eprintln!("  scryer-core briefs <leads.json> <katalog>    (SCRYER_DNS=serwer, SCRYER_DNS_WORKERS=8)");
            eprintln!("  scryer-core audit <leads.json>               (równoległy DNS-audit → JSON; SCRYER_OUT, SCRYER_DNS_WORKERS)");
            eprintln!("  scryer-core send <leads.json>                (DRY-RUN domyślnie; SCRYER_CONFIRM=yes = wyślij;");
            eprintln!("                  SCRYER_RESEND_KEY=klucz, SCRYER_FROM=adres, SCRYER_DAILY_LIMIT=20, SCRYER_OUTBOX=outbox.jsonl)");
            eprintln!("  scryer-core report                            (statystyki kampanii z outbox.jsonl)");
            eprintln!("  scryer-core tenders <bzp.json>                (scoring przetargow BZP + zapis do ontologii; SCRYER_OUT=csv)");
            eprintln!("  scryer-core import <pliki...>               (leady lub ogłoszenia BZP + outbox → ontologia; SCRYER_DB=scryer.db)");
            eprintln!("  scryer-core sync-bzp [--days N] [--limit N]  (pobierz ogłoszenia z API BZP → przetargi + podmioty; SCRYER_BZP_*)");
            eprintln!("  scryer-core note <id|nazwa> <treść>          (dodaj notatkę analityka do podmiotu; audyt + wyszukiwanie)");
            eprintln!("  scryer-core export <katalog>                 (eksport JSONL wszystkich tabel + manifest sha256)");
            eprintln!("  scryer-core sync-bip [--all] [--filter X] [--limit N]  (rejestr BIP gov.pl → podmioty/kontakty/domeny KSC)");
            eprintln!("  scryer-core talus <plik.jsonl|-> [--include-events]   (alerty Talus EDR → sygnały + link do podmiotu; scoring)");
            eprintln!("  scryer-core ask <zapytanie>                 (NL-ai: 'wodociagi bez kontaktu' | dQuery: 'podmioty[tier=HOT] domeny[dmarc=brak]' | stats)");
            eprintln!("  scryer-core search [--web] <fraza>           (globalne w DB albo --web: szukaj w internecie → DNS/WWW → ontologia)");
            eprintln!("  scryer-core web <fraza>                      (wyszukiwanie internetowe: DDG/Bing + DNS + WWW → ontologia; alias: internet)");
            eprintln!("  scryer-core person <imię nazwisko>           (publiczne ślady osoby: wyszukiwarka + lokalna baza → tabela slad; alias: osoba)");
            eprintln!("  scryer-core viz                              (graf ontologii -> HTML; SCRYER_VIZ=out.html)");
            eprintln!("  scryer-core tui [--dump] [--view <nazwa>] [--size WxH]  (terminalowy dashboard na lokalnej DB)");
            eprintln!("  scryer-core serve                            (API HTTP; dashboard: scryer-core tui; SCRYER_DB, SCRYER_HOST=127.0.0.1, SCRYER_PORT=8787)");
            eprintln!("  scryer-core discover <domena|email|fraza>    (OSINT: DNS+RDAP+crt.sh+WWW+search → ontologia; SCRYER_DNS, SCRYER_SEARCH_KEY)");
            eprintln!("  scryer-core score-db                         (backfill tier_score do ontologii; SCRYER_DB)");
            eprintln!("  scryer-core recon-db                         (bulk DNS recon wszystkich domen; SCRYER_DB, SCRYER_RECON_LIMIT)");
            eprintln!("  scryer-core demo");
            std::process::exit(2);
        }
    }
}

fn cmd_score(path: &str, as_json: bool) {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("nie mogę czytać {path}: {e}"));
    let leads = score::load_json(&raw).unwrap_or_else(|e| panic!("JSON: {e}"));
    let (ranked, rep) = score::run(leads);
    println!("scryer: {}", rep.line());
    println!("manifest: {}", score::manifest_hash(&ranked));
    let (out, payload, label) = if as_json {
        (
            std::env::var("SCRYER_OUT").unwrap_or_else(|_| "scryer-export.json".into()),
            score::export_json(&ranked),
            "JSON",
        )
    } else {
        (
            std::env::var("SCRYER_OUT").unwrap_or_else(|_| "brevo-import.csv".into()),
            score::export_csv(&ranked),
            "CSV",
        )
    };
    std::fs::write(&out, payload).expect("zapis eksportu");
    println!("{label} → {out}");
    for l in ranked.iter().take(10) {
        println!(
            "  [{:>3}] {:4} {:24} {}",
            l.score(),
            l.tier(),
            l.org,
            l.email
        );
    }
}

fn cmd_briefs(path: &str, outdir: &str) {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("nie mogę czytać {path}: {e}"));
    let leads: Vec<Lead> = score::load_json(&raw).unwrap_or_else(|e| panic!("JSON: {e}"));
    let (ranked, rep) = score::run(leads);
    let server = std::env::var("SCRYER_DNS").unwrap_or_else(|_| "1.1.1.1".into());
    println!("scryer: {} | dns-audit via {server}...", rep.line());

    let audits = store::audit_all(&ranked, &server);
    let dir = Path::new(outdir);
    std::fs::create_dir_all(dir).expect("tworzenie katalogu");

    // snapshot JSON
    store::write_json(
        &dir.join("snapshot.json"),
        &export::snapshot_json(&ranked, &audits),
    )
    .expect("zapis snapshot");
    // briefy .md per lead
    let mut n = 0;
    for l in &ranked {
        let audit = l.effective_domain().and_then(|d| audits.get(&d));
        let md = export::brief_markdown(l, audit);
        let slug = slugify(&l.org);
        std::fs::write(dir.join(format!("{slug}.md")), md).expect("zapis briefu");
        n += 1;
    }
    println!("briefs → {outdir}/ ({n} plików) + snapshot.json");
    // top-5 z amunicją
    for l in ranked.iter().take(5) {
        if let Some(d) = l.effective_domain() {
            if let Some(a) = audits.get(&d) {
                if a.is_attack_surface_signal() {
                    println!("  [AMUNICJA] {} ({}): {}", l.org, d, a.findings.join("; "));
                }
            }
        }
    }
}

fn cmd_audit(path: &str) {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("nie mogę czytać {path}: {e}"));
    let leads = score::load_json(&raw).unwrap_or_else(|e| panic!("JSON: {e}"));
    let (ranked, rep) = score::run(leads);
    let server = std::env::var("SCRYER_DNS").unwrap_or_else(|_| "1.1.1.1".into());
    println!(
        "scryer: {} | równoległy DNS-audit via {} (workers: {})",
        rep.line(),
        server,
        std::env::var("SCRYER_DNS_WORKERS").unwrap_or_else(|_| "8".into())
    );

    let audits = store::audit_all(&ranked, &server);
    let mut critical = 0;
    let mut high = 0;
    for a in audits.values() {
        match a.risk {
            export::Risk::Critical => critical += 1,
            export::Risk::High => high += 1,
            _ => {}
        }
    }
    let out = std::env::var("SCRYER_OUT").unwrap_or_else(|_| "dns-audit.json".into());
    let payload = serde_json::json!({
        "engine": "scryer-core",
        "version": env!("CARGO_PKG_VERSION"),
        "count": audits.len(),
        "critical": critical,
        "high": high,
        "audits": audits.values().collect::<Vec<_>>(),
    });
    std::fs::write(
        &out,
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into()),
    )
    .expect("zapis audytu");
    println!(
        "audit: {} domen | critical={} high={} | JSON → {out}",
        audits.len(),
        critical,
        high
    );
    for (d, a) in &audits {
        if matches!(a.risk, export::Risk::Critical | export::Risk::High) {
            println!(
                "  [{:8}] {:3}/100 {} — {}",
                a.risk.to_string(),
                a.hygiene,
                d,
                a.findings.join("; ")
            );
        }
    }
}

fn cmd_demo() {
    println!("seed demo: seed/leads-demo.json → score");
    cmd_score("seed/leads-demo.json", false);
}

fn db_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("SCRYER_DB") {
        return std::path::PathBuf::from(p);
    }
    // domyślnie STABILNA ścieżka użytkownika (XDG data), nie cwd — tak żeby
    // przypadkiem nie wstać na fixture/testowej bazie z katalogu projektu
    let data = std::env::var("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            std::path::PathBuf::from(home).join(".local/share")
        });
    let p = data.join("scryer/session.db");
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    p
}

fn cmd_import(paths: &[String]) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let mut total = 0usize;
    let mut total_tenders = 0usize;
    for p in paths {
        let raw = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("nie mogę czytać {p}: {e}"));
        // Rozpoznaj format po kluczach: leady (email/leads) albo BZP (items/tytul).
        match detect_import_format(&raw) {
            Ok("leads") => match o.import_leads_json(&raw) {
                Ok(n) => {
                    println!("  {p}: {n} leadów → ontologia");
                    total += n;
                }
                Err(e) => eprintln!("  {p}: BŁĄD {e}"),
            },
            Ok("bzp") => match o.import_bzp_json(&raw) {
                Ok(n) => {
                    println!("  {p}: {n} przetargów → ontologia");
                    total_tenders += n;
                }
                Err(e) => eprintln!("  {p}: BŁĄD {e}"),
            },
            Ok(_) => {
                eprintln!("  {p}: BŁĄD nieznany format JSON (oczekiwano leadów lub ogłoszeń BZP)")
            }
            Err(e) => eprintln!("  {p}: BŁĄD JSON: {e}"),
        }
    }
    // migracja outboxu → interakcje (suppression w grafie)
    let mut n_int = 0usize;
    if let Ok(raw) = std::fs::read_to_string("outbox.jsonl") {
        for line in raw.lines() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                if v["status"] == "sent" {
                    let _ = o.log_interakcja(&ontology::NewInterakcja {
                        typ: "email_sent".into(),
                        kierunek: "out".into(),
                        email: v["email"].as_str().unwrap_or("").to_lowercase(),
                        temat: v["subject"].as_str().unwrap_or("").into(),
                        ts: v["ts"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                        wynik: "-".into(),
                        ref_id: v["via"].as_str().unwrap_or("").into(),
                    });
                    n_int += 1;
                }
            }
        }
    }
    println!(
        "import: {total} podmiotów/kontaktów, {total_tenders} przetargów, {n_int} interakcji → {}",
        db_path().display()
    );
}

fn cmd_ask(q: &str) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    // "person <imię nazwisko>" → publiczne ślady osoby
    if let Some(name) = intel::person_query(q) {
        run_person_search(&o, name);
        return;
    }
    // "internet <fraza>", "web <fraza>", "google <fraza>" → wyszukiwanie w sieci
    if let Some(phrase) = intel::internet_query(q) {
        run_web_search(&o, phrase);
        return;
    }
    // Składnia dQuery ([...], ! / -) idzie wprost do parsera zapytań — inaczej
    // NL-plan łapie np. "limit 5" jako filtr populacji.
    let is_dquery =
        q.contains('[') || q.starts_with('!') || q.starts_with('-') || q.starts_with("limit ");
    if is_dquery || (q != "hot-nodmarc" && q != "bez-kontaktu-30d" && q != "stats") {
        // spróbuj NL (intel); jak zrozumie — wykona; jak nie — dQuery
        if !is_dquery {
            let plan = intel::plan(q);
            if !plan.preds.is_empty() || plan.target == intel::Target::External {
                println!("AI: {}", plan.said);
                match intel::execute(&o, &plan) {
                    Ok(out) => {
                        if out["mode"] == "external" {
                            let eq = out["q"].as_str().unwrap_or("");
                            let nq = scryer_core::discovery::normalize(eq);
                            let rep = scryer_core::discovery::discover(&nq);
                            let dom = rep["domain"].as_str().unwrap_or("");
                            if !dom.is_empty() {
                                persist_report(&o, &rep);
                            }
                            println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
                        } else {
                            println!("wyników: {}", out["count"]);
                            if let Some(items) = out["items"].as_array() {
                                for it in items.iter().take(30) {
                                    println!("  {}", item_line(it));
                                }
                            }
                        }
                    }
                    Err(e) => eprintln!("błąd: {e}"),
                }
                return;
            }
        }
        match query::parse(q) {
            Ok(parsed) => {
                let rows = query::run(&o, &parsed).unwrap_or_else(|e| panic!("{e}"));
                println!("wyników: {}", rows.len());
                for r in rows {
                    println!("  {r}");
                }
            }
            Err(e) => eprintln!("błąd zapytania: {e}"),
        }
        return;
    }
    match q {
        "hot-nodmarc" => {
            let rows = o.hot_bez_dmarc().expect("zapytanie");
            println!("HOT podmioty z brakiem DMARC ({}):", rows.len());
            for (org, dom) in rows.iter().take(30) {
                println!("  {org} — {dom}");
            }
        }
        "bez-kontaktu-30d" => {
            let rows = o.bez_kontaktu_od(30).expect("zapytanie");
            println!("adresy bez kontaktu 30 dni ({}):", rows.len());
            for e in rows.iter().take(30) {
                println!("  {e}");
            }
        }
        "stats" => {
            for t in [
                "podmiot",
                "domena",
                "osoba",
                "przetarg",
                "interakcja",
                "notatka",
                "sygnal",
                "slad",
            ] {
                let n: i64 = o.count_table(t).unwrap_or_else(|e| panic!("{e}"));
                println!("  {t}: {n}");
            }
        }
        other => {
            eprintln!(
                "nieznane zapytanie: {other}. Dostępne: hot-nodmarc | bez-kontaktu-30d | stats"
            );
            std::process::exit(2);
        }
    }
}

fn cmd_note(target: &str, tresc: &str) {
    if tresc.trim().is_empty() {
        eprintln!("note: pusta treść");
        std::process::exit(2);
    }
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    match o.resolve_podmiot(target) {
        Ok(Some((id, nazwa))) => match o.add_notatka(id, "cli", tresc) {
            Ok(nid) => println!("notatka #{nid} → {nazwa} (id={id})"),
            Err(e) => {
                eprintln!("note: {e}");
                std::process::exit(1);
            }
        },
        Ok(None) => {
            eprintln!("note: nie znaleziono podmiotu: {target}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("note: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_export(dir: &str) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    match o.export_jsonl(Path::new(dir)) {
        Ok(manifest) => {
            println!("eksport JSONL → {dir}/");
            if let Some(files) = manifest["files"].as_object() {
                for (name, meta) in files {
                    println!(
                        "  {name:16} rows={:<6} sha256={}",
                        meta["rows"].as_u64().unwrap_or(0),
                        meta["sha256"].as_str().unwrap_or("")
                    );
                }
            }
            println!("manifest: {dir}/manifest.json (+ manifest.sha256)");
        }
        Err(e) => {
            eprintln!("export: {e}");
            std::process::exit(1);
        }
    }
}

/// Pobierz ogłoszenia BZP z publicznego API i zapisz do ontologii.
fn cmd_sync_bzp(args: &[String]) {
    let mut days: u32 = std::env::var("SCRYER_BZP_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    let mut limit: usize = std::env::var("SCRYER_BZP_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut min_score: u32 = std::env::var("SCRYER_BZP_MIN_SCORE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let mut notice_type =
        std::env::var("SCRYER_BZP_NOTICE_TYPE").unwrap_or_else(|_| "ContractNotice".into());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--days" if i + 1 < args.len() => {
                days = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("sync-bzp: zły --days");
                    std::process::exit(2);
                });
                i += 1;
            }
            "--limit" if i + 1 < args.len() => {
                limit = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("sync-bzp: zły --limit");
                    std::process::exit(2);
                });
                i += 1;
            }
            "--min-score" if i + 1 < args.len() => {
                min_score = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("sync-bzp: zły --min-score");
                    std::process::exit(2);
                });
                i += 1;
            }
            "--type" if i + 1 < args.len() => {
                notice_type = args[i + 1].clone();
                i += 1;
            }
            other => {
                eprintln!("sync-bzp: nieznany argument: {other}");
                eprintln!("użycie: scryer-core sync-bzp [--days N] [--limit N] [--min-score N] [--type ContractNotice]");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    println!("BZP: pobieram ogłoszenia ({notice_type}, ostatnie {days} dni, limit {limit})...");
    let tenders = match bzp::fetch_recent(days, limit, &notice_type) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("sync-bzp: {e}");
            std::process::exit(1);
        }
    };
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    if let Err(e) = o.import_tenders(&tenders) {
        eprintln!("sync-bzp: zapis: {e}");
        std::process::exit(1);
    }
    let mut scored: Vec<(u32, &bzp::Tender)> =
        tenders.iter().map(|t| (bzp::score(t).score, t)).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    let mut leads = 0usize;
    for (sc, t) in &scored {
        if *sc >= min_score
            && !t.org.trim().is_empty()
            && o.ensure_podmiot_from_org(&t.org, &t.nip, &t.city, &t.province)
                .is_ok()
        {
            leads += 1;
        }
    }
    let summary = format!(
        "{} ogłoszeń, {} podmiotów (score>={}), BZP API",
        tenders.len(),
        leads,
        min_score
    );
    o.log_audyt("cli", "sync-bzp", &summary);
    println!(
        "sync-bzp: {} przetargów → ontologia | {summary}",
        tenders.len()
    );
    for (sc, t) in scored.iter().take(10) {
        if *sc >= min_score {
            println!(
                "  [{:>2} {}] {} — {}",
                sc,
                bzp::tier(&bzp::Match {
                    score: *sc,
                    reasons: Vec::new()
                }),
                t.org,
                t.title
            );
        }
    }
}

/// Rejestr BIP (gov.pl) → podmioty KSC (zdrowie/woda/energia/transport/admin/edukacja).
fn cmd_sync_bip(args: &[String]) {
    let mut limit: usize = std::env::var("SCRYER_BIP_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    let mut all = false;
    let mut filter = String::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => all = true,
            "--filter" if i + 1 < args.len() => {
                filter = args[i + 1].clone();
                i += 1;
            }
            "--limit" if i + 1 < args.len() => {
                limit = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("sync-bip: zły --limit");
                    std::process::exit(2);
                });
                i += 1;
            }
            other => {
                eprintln!("sync-bip: nieznany argument: {other}");
                eprintln!("użycie: scryer-core sync-bip [--all] [--filter tekst] [--limit N]");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    println!("BIP: pobieram rejestr aktywnych podmiotów (gov.pl)...");
    let subjects = match bip::fetch_subjects() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sync-bip: {e}");
            std::process::exit(1);
        }
    };
    let total = subjects.len();
    let needle = ontology::fold_str(&filter);
    let mut selected: Vec<(&bip::BipSubject, Option<&'static str>)> = subjects
        .iter()
        .filter_map(|s| {
            let sec = bip::classify_sector(&s.name);
            if all {
                Some((s, sec))
            } else if !needle.is_empty() {
                if ontology::fold_str(&s.name).contains(&needle) {
                    Some((s, sec))
                } else {
                    None
                }
            } else {
                sec.map(|x| (s, Some(x)))
            }
        })
        .collect();
    selected.sort_by(|a, b| {
        bip::sector_priority(b.1)
            .cmp(&bip::sector_priority(a.1))
            .then_with(|| a.0.name.cmp(&b.0.name))
    });
    if limit > 0 {
        selected.truncate(limit);
    }
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let mut count = 0usize;
    let mut errors = 0usize;
    let mut by_sector: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    let mut with_mail = 0usize;
    for (s, sec) in &selected {
        let sektor = sec.unwrap_or("bip");
        match o.ensure_podmiot_from_bip(&s.name, &s.email, &s.url, &s.place, sektor, &s.phone) {
            Ok(_) => {
                count += 1;
                *by_sector.entry(sektor).or_default() += 1;
                if s.email.contains('@') {
                    with_mail += 1;
                }
            }
            Err(_) => errors += 1,
        }
    }
    let sectors: Vec<String> = by_sector.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let summary = format!(
        "{} z {total} podmiotów BIP, z e-mailem={}, błędy={}, sektory: {}",
        count,
        with_mail,
        errors,
        sectors.join(", ")
    );
    o.log_audyt("cli", "sync-bip", &summary);
    println!("sync-bip: {summary}");
}

/// Import alertów/zdarzeń Talus (JSONL lub JSON) do ontologii.
fn cmd_talus(args: &[String]) {
    let mut include_events = false;
    let mut path: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--include-events" => include_events = true,
            other if path.is_none() && !other.starts_with("--") => path = Some(other.to_string()),
            other => {
                eprintln!("talus: nieznany argument: {other}");
                eprintln!("użycie: scryer-core talus <plik.jsonl|-> [--include-events]");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    let Some(path) = path else {
        eprintln!("talus: podaj plik JSON/JSONL albo - (stdin)");
        std::process::exit(2);
    };
    let raw = if path == "-" {
        use std::io::Read as _;
        let mut buf = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
            eprintln!("talus: stdin: {e}");
            std::process::exit(1);
        }
        buf
    } else {
        match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("talus: nie mogę czytać {path}: {e}");
                std::process::exit(1);
            }
        }
    };
    let events = match talus::parse_events(&raw, include_events) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("talus: {e}");
            std::process::exit(1);
        }
    };
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    match o.add_talus_events(&events) {
        Ok((received, inserted, linked)) => {
            println!("talus: otrzymane={received}, nowe={inserted}, polinkowane={linked}");
            if inserted > 0 {
                println!("  przelicz scoring: scryer-core score-db");
            }
        }
        Err(e) => {
            eprintln!("talus: {e}");
            std::process::exit(1);
        }
    }
}

/// Rozpoznanie formatu pliku importu po kluczach JSON.
fn detect_import_format(raw: &str) -> Result<&'static str, String> {
    let v: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    if let Some(arr) = v.as_array() {
        let first = arr.first().and_then(|x| x.as_object());
        return Ok(match first {
            Some(obj) if obj.contains_key("email") => "leads",
            Some(_) => "bzp",
            None => "leads",
        });
    }
    if v.get("leads").is_some() {
        Ok("leads")
    } else if v.get("items").is_some() || v.get("ogloszenia").is_some() {
        Ok("bzp")
    } else {
        Ok("unknown")
    }
}

/// Wyszukiwanie globalne po wszystkich obiektach ontologii (z polskimi znakami).
fn cmd_web(phrase: &str) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    run_web_search(&o, phrase);
}

/// Wyszukiwanie internetowe (DDG lub SCRYER_SEARCH_KEY) → domeny → DNS/WWW → ontologia.
fn run_web_search(o: &ontology::Ontology, phrase: &str) {
    match intel::internet_search(o, phrase) {
        Ok(out) => {
            if let Some(s) = out["said"].as_str() {
                if !s.is_empty() {
                    println!("AI: {s}");
                }
            }
            let count = out["count"].as_i64().unwrap_or(0);
            println!("internet: {phrase} → wyników: {count} (zapisane w ontologii)");
            if count == 0 {
                if let Some(err) = out["web"]["error"].as_str() {
                    eprintln!("  błąd wyszukiwarki: {err}");
                } else {
                    println!("  brak wyników (spróbuj innej frazy)");
                }
                return;
            }
            if let Some(items) = out["items"].as_array() {
                for it in items {
                    let dom = it["domain"].as_str().unwrap_or("-");
                    let title = it["title"].as_str().unwrap_or("");
                    let mx = if it["mx"].as_bool().unwrap_or(false) {
                        format!("MX:{}", it["mx_provider"].as_str().unwrap_or("tak"))
                    } else {
                        "brak-MX".to_string()
                    };
                    let dmarc = if it["dmarc"].is_string() {
                        "DMARC"
                    } else {
                        "brak-DMARC"
                    };
                    let https = match it["https"].as_bool() {
                        Some(true) => "HTTPS",
                        Some(false) => "brak-HTTPS",
                        None => "HTTPS=?",
                    };
                    println!("  [{mx} · {dmarc} · {https}] {dom} — {title}");
                    if let Some(url) = it["url"].as_str() {
                        println!("      {url}");
                    }
                }
            }
        }
        Err(e) => eprintln!("błąd wyszukiwania internetowego: {e}"),
    }
}

fn cmd_person(name: &str) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    run_person_search(&o, name);
}

/// Publiczne ślady osoby (otwarte źródła + lokalna baza) → wydruk i zapis w `slad`.
fn run_person_search(o: &ontology::Ontology, name: &str) {
    match intel::person_search(o, name) {
        Ok(out) => {
            if let Some(s) = out["said"].as_str() {
                println!("{s}");
            }
            if let Some(errs) = out["errors"].as_array() {
                for e in errs {
                    if let Some(e) = e.as_str() {
                        eprintln!("  uwaga: {e}");
                    }
                }
            }
            let traces = out["traces"].as_array().cloned().unwrap_or_default();
            if traces.is_empty() {
                println!("  brak publicznych śladów w sieci dla tej osoby");
            } else {
                for it in &traces {
                    let dom = it["domain"].as_str().unwrap_or("-");
                    let title = it["title"].as_str().unwrap_or("");
                    let url = it["url"].as_str().unwrap_or("");
                    println!("  [{dom}] {title}");
                    println!("      {url}");
                    let snip = it["snippet"].as_str().unwrap_or("");
                    if !snip.is_empty() {
                        println!("      {snip}");
                    }
                }
            }
            if let Some(local) = out["local"].as_array() {
                for sec in local {
                    let obj = sec["object"].as_str().unwrap_or("");
                    if let Some(rows) = sec["rows"].as_array() {
                        if rows.is_empty() {
                            continue;
                        }
                        println!("lokalnie — {obj} ({}):", rows.len());
                        for r in rows.iter().take(10) {
                            println!("  {}", r.as_str().unwrap_or(""));
                        }
                    }
                }
            }
            println!(
                "źródła: publiczne wyniki wyszukiwarki i otwarte strony (zapisane w tabeli slad)."
            );
        }
        Err(e) => eprintln!("błąd person: {e}"),
    }
}

fn cmd_search(phrase: &str) {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let limit: usize = std::env::var("SCRYER_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .min(500);
    match query::search_all(&o, phrase, limit) {
        Ok(sections) => {
            let mut total = 0usize;
            for (obj, rows) in sections {
                println!("{obj} ({}):", rows.len());
                for r in &rows {
                    println!("  {r}");
                }
                total += rows.len();
            }
            println!("łącznie: {total}");
        }
        Err(e) => {
            eprintln!("błąd wyszukiwania: {e}");
            std::process::exit(1);
        }
    }
}

fn persist_report(o: &ontology::Ontology, rep: &serde_json::Value) {
    scryer_core::server::persist_discovery(o, rep);
    if let Some(dom) = rep["domain"].as_str() {
        if !dom.is_empty() {
            o.log_audyt("cli-ai", "recon", dom);
        }
    }
}

/// jednolinijkowy wydruk podmiotu/interakcji z JSON wyniku AI
fn item_line(it: &serde_json::Value) -> String {
    if let Some(nazwa) = it["nazwa"].as_str() {
        format!(
            "[{:>3}] {:36} {:14} {:16} pop={}",
            it["score"].as_i64().unwrap_or(0),
            nazwa,
            it["sektor"].as_str().unwrap_or("-"),
            it["miasto"].as_str().unwrap_or("-"),
            it["pop"].as_i64().unwrap_or(0),
        )
    } else if let Some(email) = it["email"].as_str() {
        format!("  ✉ {} — {}", email, it["temat"].as_str().unwrap_or(""))
    } else if let Some(tytul) = it["tytul"].as_str() {
        format!(
            "  [{}] {} — {}",
            it["score"].as_i64().unwrap_or(0),
            tytul,
            it["org"].as_str().unwrap_or("")
        )
    } else {
        it.to_string()
    }
}

fn cmd_discover(q: &str) {
    use scryer_core::discovery;
    let query = discovery::normalize(q);
    println!("discovery: {} (kind: {:?})", query.phrase, query.kind);
    let rep = discovery::discover(&query);

    // zapis do ontologii (pełny persist: domeny, wskaźniki, meta, audyt)
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let dom = rep["domain"].as_str().unwrap_or("");
    if !dom.is_empty() {
        scryer_core::server::persist_discovery(&o, &rep);
        o.log_audyt("cli", "discover", dom);
    }

    println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
}

fn cmd_tui(args: &[String]) {
    let mut view = "pulpit".to_string();
    let mut size = "120x40".to_string();
    let mut dump = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dump" => dump = true,
            "--view" if i + 1 < args.len() => {
                view = args[i + 1].clone();
                i += 1;
            }
            "--size" if i + 1 < args.len() => {
                size = args[i + 1].clone();
                i += 1;
            }
            other => {
                eprintln!("tui: nieznany argument: {other}");
                eprintln!("użycie: scryer-core tui [--dump] [--view pulpit|podmioty|domeny|przetargi|interakcje|graf|zapytanie] [--size WxH]");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    let db = db_path();
    if dump {
        match tui::dump(&db, &view, &size) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("tui: {e}");
                std::process::exit(1);
            }
        }
    } else if let Err(e) = tui::run(&db) {
        eprintln!("tui: {e}");
        std::process::exit(1);
    }
}

fn cmd_serve() {
    let db = db_path();
    // pusta baza jest OK — OSINT-first zbuduje ją z internetu (schemat tworzy
    // Ontology::open); stary wymóg "najpierw import" nie obowiązuje
    if let Some(dir) = db.parent() {
        if !dir.as_os_str().is_empty() && !dir.exists() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let host = std::env::var("SCRYER_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port: u16 = std::env::var("SCRYER_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8787);
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    if let Err(e) = rt.block_on(server::serve(db, &host, port)) {
        eprintln!("serve: {e}");
        std::process::exit(1);
    }
}

fn cmd_viz() {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let out = std::env::var("SCRYER_VIZ").unwrap_or_else(|_| "ontology.html".into());
    match viz::export_html(&o, &out) {
        Ok(n) => println!("viz: {n} podmiotów → {out} (otwórz w przeglądarce)"),
        Err(e) => eprintln!("viz błąd: {e}"),
    }
}

fn cmd_tenders(path: &str) {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("nie mogę czytać {path}: {e}"));
    let tenders = bzp::load(&raw).unwrap_or_else(|e| panic!("JSON: {e}"));
    let mut rows: Vec<(u32, &bzp::Tender, Vec<String>)> = tenders
        .iter()
        .map(|t| {
            let m = bzp::score(t);
            (m.score, t, m.reasons)
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    println!("scryer: {} ogłoszeń → dopasowanie pod Talus", rows.len());
    let out = std::env::var("SCRYER_OUT").unwrap_or_else(|_| "tenders-ranked.csv".into());
    let mut csv = String::from("SCORE;TIER;TITLE;ORG;DEADLINE;URL;REASONS\n");
    let mut shown = 0;
    for (sc, t, reasons) in &rows {
        let tier = bzp::tier(&bzp::Match {
            score: *sc,
            reasons: Vec::new(),
        });
        if *sc >= 8 {
            println!("  [{:>2} {}] {} — {}", sc, tier, t.org, t.title);
            println!("        deadline: {} | {}", t.deadline, t.url);
            shown += 1;
        }
        let esc = |s: &str| s.replace(';', ",").replace('\n', " ");
        csv.push_str(&format!(
            "{};{};{};{};{};{};{}\n",
            sc,
            tier,
            esc(&t.title),
            esc(&t.org),
            esc(&t.deadline),
            esc(&t.url),
            esc(&reasons.join(" | ")),
        ));
    }
    std::fs::write(&out, csv).expect("zapis CSV");
    println!("pasujących (>=8): {shown} | CSV → {out}");
    // Zapis do lokalnej ontologii, żeby TUI/API/dQuery widziały przetargi.
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    match o.import_bzp_json(&raw) {
        Ok(n) => println!("ontologia: {n} przetargów → {}", db_path().display()),
        Err(e) => eprintln!("ontologia: BŁĄD {e}"),
    }
}

fn cmd_send(path: &str) {
    let raw =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("nie mogę czytać {path}: {e}"));
    let leads: Vec<Lead> = score::load_json(&raw).unwrap_or_else(|e| panic!("JSON: {e}"));
    let (ranked, rep) = score::run(leads);
    println!("scryer: {} — kampania (top {})", rep.line(), ranked.len());
    let outbox = std::env::var("SCRYER_OUTBOX").unwrap_or_else(|_| "outbox.jsonl".into());
    let records = send::run_campaign_graph(&ranked, &outbox);
    let (mut sent, mut dry, mut skip_mx, mut skip_lim, mut err) = (0, 0, 0, 0, 0);
    for r in &records {
        match r.status.as_str() {
            "sent" => sent += 1,
            "dry_run" => dry += 1,
            "skipped_no_mx" => skip_mx += 1,
            "skipped_limit" => skip_lim += 1,
            _ => err += 1,
        }
    }
    println!("sent={sent} dry_run={dry} skipped_no_mx={skip_mx} skipped_limit={skip_lim} skipped_suppressed={} errors={err}",
        records.iter().filter(|r| r.status == "skipped_suppressed").count());
    println!("audyt → {outbox}");
    if dry > 0 {
        println!("⚠ DRY-RUN: nic nie wyszło. Aby wysłać naprawdę: SCRYER_CONFIRM=yes");
    }
    for r in records.iter().take(10) {
        println!("  [{:14}] {:40} {}", r.status, r.email, r.via);
    }
}

fn slugify(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Backfill tier_score do zywej ontologii: liczy score wg regul kampanii
/// (sektor + kontakt/DMARC + instytucja + zachodniopomorskie - freemail)
/// i zapisuje do podmiot.tier_score. Idempotentny. Log do audytu.
fn cmd_score_db() {
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let (updated, hot, warm, cold) = o.backfill_tier_scores();
    println!("tier_score backfill: zaktualizowano {updated} podmiotow (HOT={hot} WARM={warm} COLD={cold})");
}

/// Bulk rekonesans pocztowy wszystkich domen z ontologii (tylko DNS:
/// MX + SPF + DMARC + provider fingerprint). Kolejka: HOT najpierw.
/// Bez WWW/search = zero throttle. Postep na stdout co 25 domen.
fn cmd_recon_db() {
    use scryer_core::discovery;
    let o = ontology::Ontology::open(&db_path()).expect("otwarcie ontologii");
    let limit: usize = std::env::var("SCRYER_RECON_LIMIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    let domeny = o.domeny_do_recon(limit).expect("lista domen");
    let total = domeny.len();
    println!("recon-db: {total} domen w kolejce (HOT najpierw)");
    let (mut done, mut mx_ok, mut spf_n, mut dmarc_n, mut fresh) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    for (dom, _pid, mial_dmarc) in &domeny {
        let r = discovery::mail_recon(dom);
        o.zapisz_recon_mail(
            dom,
            r.mx,
            &r.mx_provider,
            r.spf.as_deref(),
            r.dmarc.as_deref(),
        );
        if r.mx {
            mx_ok += 1;
        }
        if r.spf.is_some() {
            spf_n += 1;
        }
        if r.dmarc.is_some() {
            dmarc_n += 1;
        }
        if r.dmarc.is_some() && !*mial_dmarc {
            fresh += 1;
        }
        done += 1;
        if done % 25 == 0 {
            println!(
                "  {done}/{total} ... MX={mx_ok} SPF={spf_n} DMARC={dmarc_n} (nowe DMARC: {fresh})"
            );
        }
    }
    println!("recon-db DONE: {done} domen | MX={mx_ok} SPF={spf_n} DMARC={dmarc_n} | nowe DMARC: {fresh}");
    o.log_audyt(
        "cli",
        "recon-db",
        &format!("{done} domen, MX={mx_ok}, SPF={spf_n}, DMARC={dmarc_n}, nowe DMARC={fresh}"),
    );
}
