//! ontology — warstwa decyzyjna Scryera (wzorzec: Palantir Ontology).
//!
//! Semantyka (obiekty + linki) i kinetyka (akcje z audytem) na jednym
//! pliku SQLite. Deterministyczna, audytowalna, air-gap friendly:
//! jeden plik = cała wiedza; wszystko da się wyeksportować z powrotem
//! do JSONL + manifest sha256.
//!
//! Zasady:
//! 1. Każdy obiekt niesie źródła[] (pochodzenie danych).
//! 2. Każda akcja (wysłany mail, suppression) = wiersz Interakcji/Audyt.
//! 3. LLM/agent pisze WYŁĄCZNIE przez akcje — nigdy prosto do tabel.

use rusqlite::{params, Connection, Result as SqlResult};
use sha2::{Digest, Sha256};
use std::path::Path;

pub struct Ontology {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct Podmiot {
    pub id: i64,
    pub nazwa: String,
    pub nip: String,
    pub sektor: String,
    pub wojewodztwo: String,
    pub miasto: String,
    pub pop: i64,
    pub ksc_status: String, // nieznany|wpisany|wysoki
    pub tier_score: i64,
}

#[derive(Debug, Clone)]
pub struct Domena {
    pub id: i64,
    pub nazwa: String,
    pub mx: bool,
    pub spf: Option<String>,
    pub dmarc: Option<String>,
    pub podmiot_id: i64,
}

#[derive(Debug, Clone)]
pub struct Interakcja {
    pub id: i64,
    pub typ: String,      // email_sent|email_recv|call|odpowiedz|notatka
    pub kierunek: String, // out|in|-
    pub email: String,
    pub podmiot_id: Option<i64>,
    pub temat: String,
    pub ts: i64,
    pub wynik: String,  // odpowiedziano|brak|optout|pilot|-
    pub ref_id: String, // message-id / identyfikator w outbox.jsonl
}

impl Ontology {
    /// Audyt (kto/co/kiedy) — zapis akcji do tabeli audyt.
    pub fn log_audyt(&self, aktor: &str, akcja: &str, szczegoly: &str) {
        let _ = self.conn.execute(
            "INSERT INTO audyt (ts, aktor, akcja, szczegoly) VALUES (?1, ?2, ?3, ?4)",
            params![now_secs(), aktor, akcja, szczegoly],
        );
    }

    /// id podmiotu powiązanego z domeną (jeśli jest).
    pub fn podmiot_id_by_domena(&self, domena: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT podmiot_id FROM domena WHERE nazwa = ?1",
                params![domena],
                |r| r.get(0),
            )
            .ok()
    }

    /// Uzupełnij metadane podmiotu z discovery (tylko puste pola — nie nadpisujemy).
    pub fn fill_podmiot_meta(
        &self,
        id: i64,
        miasto: Option<&str>,
        www: Option<&str>,
        opis: Option<&str>,
        telefon: Option<&str>,
    ) {
        if let Some(m) = miasto {
            if !m.is_empty() {
                let _ = self.conn.execute(
                    "UPDATE podmiot SET miasto = COALESCE(NULLIF(miasto,''), ?1) WHERE id = ?1",
                    params![id, m],
                );
            }
        }
        if let Some(w) = www {
            if !w.is_empty() {
                let _ = self.conn.execute(
                    "UPDATE podmiot SET zrodla = COALESCE(NULLIF(zrodla,''), ?1) WHERE id = ?1",
                    params![id, w],
                );
            }
        }
        if let Some(o) = opis {
            if !o.is_empty() {
                let _ = self.conn.execute(
                    "UPDATE podmiot SET opis = COALESCE(NULLIF(opis,''), ?1) WHERE id = ?2",
                    params![o, id],
                );
            }
        }
        if let Some(t) = telefon {
            if !t.is_empty() {
                let _ = self.conn.execute(
                    "UPDATE osoba SET telefon = COALESCE(NULLIF(telefon,''), ?1)
                     WHERE podmiot_id = ?2 AND rola = 'kontakt'",
                    params![t, id],
                );
            }
        }
    }

    /// Ustaw spf/dmarc na domenie po discovery.
    pub fn set_domena_mail(&self, domena: &str, spf: Option<&str>, dmarc: Option<&str>) {
        let _ = self.conn.execute(
            "UPDATE domena SET spf = COALESCE(?1, spf), dmarc = COALESCE(?2, dmarc) WHERE nazwa = ?3",
            params![spf, dmarc, domena],
        );
    }

    /// Zapis wskaźnika infrastruktury (pasywny DNS): ip/mx/ns → domena.
    /// Idempotentny (UNIQUE typ+wartość+domena); odświeża zobaczono_ts.
    pub fn upsert_wskaznik(&self, typ: &str, wartosc: &str, domena_id: i64) {
        let _ = self.conn.execute(
            "INSERT INTO wskaznik (typ, wartosc, domena_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(typ, wartosc, domena_id) DO UPDATE SET zobaczono_ts = unixepoch()",
            params![typ, wartosc, domena_id],
        );
    }

    /// OSINT-first: podmiot dla domeny — istnieje → id; nie ma → tworzy encję
    /// (nazwa z audytu WWW lub sama domena, sektor 'websearch'). Idempotentny.
    pub fn ensure_podmiot_by_domena(&self, domena: &str, nazwa: Option<&str>) -> SqlResult<i64> {
        if let Some(id) = self.podmiot_id_by_domena(domena) {
            return Ok(id);
        }
        let nazwa = nazwa
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| domena.to_string());
        let id = self.upsert_podmiot(&NewPodmiot {
            nazwa,
            nip: String::new(),
            sektor: "websearch".into(),
            wojewodztwo: String::new(),
            miasto: String::new(),
            pop: 0,
            zrodla: "internet".into(),
        })?;
        self.upsert_domena(domena, false, id)?;
        Ok(id)
    }

    /// Upsert domeny bez wiązania z podmiotem (discovery znalezione, nie klasyfikowane).
    /// Zwraca id; podmiot_id = 0 oznacza „bez ownera” w kontekście discovery.
    pub fn upsert_domena_free(&self, nazwa: &str, mx: bool) -> SqlResult<i64> {
        // juz istnieje → tylko update mx
        if let Ok(id) = self.conn.query_row(
            "SELECT id FROM domena WHERE nazwa=?1",
            params![nazwa],
            |r| r.get::<_, i64>(0),
        ) {
            let _ = self
                .conn
                .execute("UPDATE domena SET mx=?1 WHERE id=?2", params![mx, id]);
            return Ok(id);
        }
        // schema wymaga podmiot_id NOT NULL — używaj tylko z właścicielem; free → panic-free fallback:
        // tworzymy wirtualny podmiot "(internet)" raz i.linkujemy
        let owner: i64 = self.conn.query_row(
            "SELECT id FROM podmiot WHERE nazwa = '(internet)' LIMIT 1",
            [],
            |r| r.get(0),
        ).or_else(|_| {
            self.conn.execute(
                "INSERT INTO podmiot (nazwa, nip, sektor, zrodla) VALUES ('(internet)', NULL, 'discovery', 'discovery')",
                [],
            )
            .map(|_| self.conn.last_insert_rowid())
        })?;
        self.upsert_domena(nazwa, mx, owner)
    }

    /// Rejestruj funkcje SQL (fold_search: ascii-fold + lower dla wyszukiwania
    /// odpornego na polskie znaki — "krakow" znajdzie "Kraków").
    /// `fold` zwraca foldowany tekst (do LIKE/porównań).
    pub fn register_sql_functions(&self) {
        use rusqlite::functions::FunctionFlags;
        self.conn
            .create_scalar_function(
                "fold_search",
                2,
                FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
                |ctx| {
                    // NULL (np. pusty NIP) traktujemy jako pusty string — błąd tutaj
                    // wywaliłby cały STEP zapytania i po cichu zerował wyniki.
                    let a: Option<String> = ctx.get(0).unwrap_or(None);
                    let b: Option<String> = ctx.get(1).unwrap_or(None);
                    Ok(fold_search(&a.unwrap_or_default())
                        .contains(&fold_search(&b.unwrap_or_default())))
                },
            )
            .ok(); // idempotentne; kolizja = trudno, LIKE nadal działa
        self.conn
            .create_scalar_function(
                "fold",
                1,
                FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
                |ctx| {
                    let a: Option<String> = ctx.get(0).unwrap_or(None);
                    Ok(fold_search(&a.unwrap_or_default()))
                },
            )
            .ok();
    }

    /// Otwórz (lub utwórz) bazę ontologii i zasiguruj schemat.
    pub fn open(path: &Path) -> SqlResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        // migracje lekkie (idempotentne): starsze bazy nie maja mx_provider/opis
        let _ = conn.execute_batch("ALTER TABLE domena ADD COLUMN mx_provider TEXT DEFAULT '';");
        let _ = conn.execute_batch("ALTER TABLE podmiot ADD COLUMN opis TEXT DEFAULT '';");
        let o = Self { conn };
        // funkcje dostępne dla WSZYSTKICH wywołań (CLI, API, TUI) — bez tego
        // zapytania NL/dQuery z fold_search kończyły się błędem SQL.
        o.register_sql_functions();
        Ok(o)
    }

    pub fn open_memory() -> SqlResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    /// Dostęp do połączenia (dla modułu zapytań).
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Upsert podmiotu po NIP (fallback: nazwa+miasto). Zwraca id.
    pub fn upsert_podmiot(&self, p: &NewPodmiot) -> SqlResult<i64> {
        // pusty NIP = NULL (inaczej UNIQUE(nip) kolizja wszystkich "bez NIP")
        let nip: Option<String> = if p.nip.trim().is_empty() {
            None
        } else {
            Some(p.nip.trim().to_string())
        };
        let id: i64 = if let Some(n) = &nip {
            let mut stmt = self.conn.prepare_cached(
                "INSERT INTO podmiot (nazwa, nip, sektor, wojewodztwo, miasto, pop, zrodla)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(nip) DO UPDATE SET
                   nazwa=excluded.nazwa, sektor=excluded.sektor,
                   wojewodztwo=excluded.wojewodztwo, miasto=excluded.miasto,
                   pop=MAX(pop, excluded.pop)
                 RETURNING id",
            )?;
            stmt.query_row(
                params![
                    p.nazwa,
                    n,
                    p.sektor,
                    p.wojewodztwo,
                    p.miasto,
                    p.pop,
                    p.zrodla
                ],
                |r| r.get(0),
            )?
        } else {
            self.conn.execute(
                "INSERT INTO podmiot (nazwa, nip, sektor, wojewodztwo, miasto, pop, zrodla)
                 VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6)",
                params![p.nazwa, p.sektor, p.wojewodztwo, p.miasto, p.pop, p.zrodla],
            )?;
            self.conn.last_insert_rowid()
        };
        Ok(id)
    }

    /// Upsert domeny (klucz: nazwa) i podlinkowanie do podmiotu.
    pub fn upsert_domena(&self, nazwa: &str, mx: bool, podmiot_id: i64) -> SqlResult<i64> {
        self.conn.execute(
            "INSERT INTO domena (nazwa, mx, podmiot_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(nazwa) DO UPDATE SET mx=excluded.mx",
            params![nazwa, mx, podmiot_id],
        )?;
        self.conn.query_row(
            "SELECT id FROM domena WHERE nazwa=?1",
            params![nazwa],
            |r| r.get(0),
        )
    }

    /// Zapis interakcji (kinetyka: wysłany/odebrany mail, notatka).
    pub fn log_interakcja(&self, i: &NewInterakcja) -> SqlResult<i64> {
        let podmiot_id = self.podmiot_by_email(&i.email)?;
        self.conn.execute(
            "INSERT INTO interakcja (typ, kierunek, email, podmiot_id, temat, ts, wynik, ref_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![i.typ, i.kierunek, i.email, podmiot_id, i.temat, i.ts, i.wynik, i.ref_id],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Podmiot po emailu (przez domena->podmiot fallback: dopasowanie po domenie maila).
    pub fn podmiot_by_email(&self, email: &str) -> SqlResult<Option<i64>> {
        let dom = email.split('@').nth(1).unwrap_or("").to_lowercase();
        if dom.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.id FROM podmiot p
             JOIN domena d ON d.podmiot_id = p.id
             WHERE ?1 LIKE '%' || d.nazwa
             ORDER BY LENGTH(d.nazwa) DESC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![format!("@{dom}")])?;
        if let Some(r) = rows.next()? {
            Ok(Some(r.get(0)?))
        } else {
            Ok(None)
        }
    }

    /// Suppression z grafu: czy wysłaliśmy już kampanijny mail na ten adres?
    pub fn is_suppressed(&self, email: &str) -> SqlResult<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT COUNT(*) FROM interakcja WHERE email=?1 AND typ='email_sent'",
        )?;
        let n: i64 = stmt.query_row(params![email.to_lowercase()], |r| r.get(0))?;
        Ok(n > 0)
    }

    /// Migracja: wczytaj leady z seeda JSON do ontologii. Zwraca liczbę wstawionych.
    pub fn import_leads_json(&self, raw: &str) -> Result<usize, String> {
        #[derive(serde::Deserialize)]
        struct L {
            org: String,
            email: String,
            #[serde(default)]
            domain: String,
            #[serde(default)]
            sector: String,
            #[serde(default)]
            voivodeship: String,
            #[serde(default, alias = "miejscowosc")]
            city: String,
            #[serde(default)]
            pop: i64,
            #[serde(default)]
            nip: String,
            #[serde(default)]
            source: String,
        }
        #[derive(serde::Deserialize)]
        struct W {
            #[serde(default)]
            leads: Vec<L>,
        }
        let leads: Vec<L> = if let Ok(v) = serde_json::from_str::<Vec<L>>(raw) {
            v
        } else {
            serde_json::from_str::<W>(raw)
                .map_err(|e| format!("JSON: {e}"))?
                .leads
        };
        let mut n = 0usize;
        let mut skipped = 0usize;
        for l in leads {
            let dom = if l.domain.is_empty() {
                l.email.split('@').nth(1).unwrap_or("").to_string()
            } else {
                l.domain.clone()
            };
            let pid = match self.upsert_podmiot(&NewPodmiot {
                nazwa: l.org.clone(),
                nip: l.nip.clone(),
                sektor: l.sector.clone(),
                wojewodztwo: l.voivodeship.clone(),
                miasto: l.city.clone(),
                pop: l.pop,
                zrodla: l.source.clone(),
            }) {
                Ok(id) => id,
                Err(rusqlite::Error::SqliteFailure(_, _)) => {
                    skipped += 1;
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            if !dom.is_empty() {
                self.upsert_domena(&dom, true, pid)
                    .map_err(|e| e.to_string())?;
            }
            self.upsert_osoba_email(&l.email, "kontakt", pid)
                .map_err(|e| e.to_string())?;
            n += 1;
        }
        if skipped > 0 {
            println!("  (pominięte duplikaty: {skipped})");
        }
        Ok(n)
    }

    /// Kontakt (osoba) upsert po emailu.
    pub fn upsert_osoba_email(&self, email: &str, rola: &str, podmiot_id: i64) -> SqlResult<i64> {
        self.conn.execute(
            "INSERT INTO osoba (email, rola, podmiot_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(email) DO UPDATE SET rola=excluded.rola",
            params![email.to_lowercase(), rola, podmiot_id],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Przetarg upsert. Klucz: url (gdy jest); bez url — tytul+org
    /// (pusty string nie może kolidować na UNIQUE(url) i zlepiać ogłoszeń).
    pub fn upsert_przetarg(
        &self,
        tytul: &str,
        org: &str,
        url: &str,
        deadline: &str,
        cpv: &str,
        match_score: i64,
    ) -> SqlResult<i64> {
        let url_opt: Option<&str> = if url.trim().is_empty() {
            None
        } else {
            Some(url.trim())
        };
        if let Some(u) = url_opt {
            self.conn.execute(
                "INSERT INTO przetarg (tytul, org, url, deadline, cpv, match_score)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(url) DO UPDATE SET
                   tytul=excluded.tytul, org=excluded.org, deadline=excluded.deadline,
                   cpv=excluded.cpv, match_score=MAX(match_score, excluded.match_score)",
                params![tytul, org, u, deadline, cpv, match_score],
            )?;
            return self
                .conn
                .query_row("SELECT id FROM przetarg WHERE url=?1", params![u], |r| {
                    r.get(0)
                });
        }
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM przetarg WHERE url IS NULL AND tytul=?1 AND COALESCE(org,'')=?2 LIMIT 1",
                params![tytul, org],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = existing {
            self.conn.execute(
                "UPDATE przetarg SET deadline=?2, cpv=?3, match_score=MAX(match_score, ?4) WHERE id=?1",
                params![id, deadline, cpv, match_score],
            )?;
            Ok(id)
        } else {
            self.conn.execute(
                "INSERT INTO przetarg (tytul, org, url, deadline, cpv, match_score)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?5)",
                params![tytul, org, deadline, cpv, match_score],
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// Import ogłoszeń BZP (JSON: array lub {"items":[...]}) do ontologii.
    /// Liczy scoring dopasowania (bzp::score) i zapisuje match_score. Idempotentny.
    pub fn import_bzp_json(&self, raw: &str) -> Result<usize, String> {
        let tenders = crate::bzp::load(raw).map_err(|e| format!("JSON BZP: {e}"))?;
        self.import_tenders(&tenders)
    }

    /// Podmiot z rejestru BIP: znajdź lub utwórz (po nazwie+miasto, potem nazwie),
    /// uzupełnij brakujące pola, dodaj kontakt e-mail i domenę do reconu.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_podmiot_from_bip(
        &self,
        nazwa: &str,
        email: &str,
        url: &str,
        miasto: &str,
        sektor: &str,
        telefon: &str,
    ) -> SqlResult<i64> {
        let nazwa = nazwa.trim();
        if nazwa.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName("pusta nazwa".into()));
        }
        let mut pid: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM podmiot WHERE fold(nazwa)=fold(?1)
                 AND COALESCE(miasto,'')=COALESCE(?2,'') LIMIT 1",
                params![nazwa, miasto],
                |r| r.get(0),
            )
            .ok();
        if pid.is_none() {
            pid = self
                .conn
                .query_row(
                    "SELECT id FROM podmiot WHERE fold(nazwa)=fold(?1) LIMIT 1",
                    params![nazwa],
                    |r| r.get(0),
                )
                .ok();
        }
        let zrodla = if url.trim().is_empty() {
            "BIP".to_string()
        } else {
            format!("BIP; {}", url.trim())
        };
        let id = match pid {
            Some(id) => {
                let _ = self.conn.execute(
                    "UPDATE podmiot SET
                       sektor = CASE WHEN COALESCE(sektor,'')='' THEN ?2 ELSE sektor END,
                       miasto = CASE WHEN COALESCE(miasto,'')='' THEN ?3 ELSE miasto END,
                       zrodla = CASE WHEN COALESCE(zrodla,'')='' THEN ?4 ELSE zrodla END
                     WHERE id = ?1",
                    params![id, sektor, miasto, zrodla],
                );
                id
            }
            None => self.upsert_podmiot(&NewPodmiot {
                nazwa: nazwa.to_string(),
                nip: String::new(),
                sektor: sektor.to_string(),
                wojewodztwo: String::new(),
                miasto: miasto.to_string(),
                pop: 0,
                zrodla,
            })?,
        };
        let email = email.trim().to_lowercase();
        if email.contains('@') {
            let dom = email.split('@').nth(1).unwrap_or("");
            if dom.contains('.') {
                let _ = self.upsert_osoba_email(&email, "bip", id);
                let _ = self.upsert_domena(dom, false, id);
                if !telefon.trim().is_empty() {
                    let _ = self.conn.execute(
                        "UPDATE osoba SET telefon = COALESCE(NULLIF(telefon,''), ?1)
                         WHERE email = ?2",
                        params![telefon.trim(), email],
                    );
                }
            }
        }
        Ok(id)
    }

    /// Zapis listy przetargów (np. z konektora BZP) do ontologii. Idempotentny.
    pub fn import_tenders(&self, tenders: &[crate::bzp::Tender]) -> Result<usize, String> {
        let mut n = 0usize;
        for t in tenders {
            let m = crate::bzp::score(t);
            self.upsert_przetarg(
                &t.title,
                &t.org,
                &t.url,
                &t.deadline,
                &t.cpv,
                m.score as i64,
            )
            .map_err(|e| e.to_string())?;
            n += 1;
        }
        Ok(n)
    }

    /// Podmiot-zamawiający z ogłoszenia BZP: znajdź lub utwórz (po NIP, potem nazwa+miasto).
    /// Idempotentny; źródło = "BZP".
    pub fn ensure_podmiot_from_org(
        &self,
        nazwa: &str,
        nip: &str,
        miasto: &str,
        wojewodztwo: &str,
    ) -> SqlResult<i64> {
        let nazwa = nazwa.trim();
        if nazwa.is_empty() {
            return Err(rusqlite::Error::InvalidParameterName("pusta nazwa".into()));
        }
        let nip = nip.trim();
        if !nip.is_empty() {
            return self.upsert_podmiot(&NewPodmiot {
                nazwa: nazwa.to_string(),
                nip: nip.to_string(),
                sektor: "bzp".into(),
                wojewodztwo: wojewodztwo.to_string(),
                miasto: miasto.to_string(),
                pop: 0,
                zrodla: "BZP".into(),
            });
        }
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM podmiot WHERE fold(nazwa)=fold(?1)
                 AND COALESCE(miasto,'')=COALESCE(?2,'') LIMIT 1",
                params![nazwa, miasto],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = existing {
            return Ok(id);
        }
        self.upsert_podmiot(&NewPodmiot {
            nazwa: nazwa.to_string(),
            nip: String::new(),
            sektor: "bzp".into(),
            wojewodztwo: wojewodztwo.to_string(),
            miasto: miasto.to_string(),
            pop: 0,
            zrodla: "BZP".into(),
        })
    }

    /// Notatka analityka do podmiotu (kinetyka: zapis z audytem, wyszukiwalny).
    pub fn add_notatka(&self, podmiot_id: i64, autor: &str, tresc: &str) -> SqlResult<i64> {
        self.conn.execute(
            "INSERT INTO notatka (podmiot_id, ts, autor, tresc) VALUES (?1, ?2, ?3, ?4)",
            params![podmiot_id, now_secs(), autor, tresc.trim()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.log_audyt(
            autor,
            "notatka",
            &format!("podmiot_id={podmiot_id} notatka_id={id}: {}", tresc.trim()),
        );
        Ok(id)
    }

    /// Sygnały Talusa dla podmiotu (najnowsze pierwsze).
    pub fn sygnaly_for(&self, podmiot_id: i64) -> SqlResult<Vec<SygnalRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT ts, COALESCE(typ,''), COALESCE(host,''), COALESCE(score,0),
                    COALESCE(powody,'')
             FROM sygnal WHERE podmiot_id=?1 ORDER BY ts DESC, id DESC LIMIT 20",
        )?;
        let rows = stmt.query_map(params![podmiot_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect()
    }

    /// Rozwiąż podmiot dla sygnału: jawne id → domena/host → organizacja.
    fn resolve_sygnal_podmiot(&self, s: &NewSygnal) -> Option<i64> {
        if let Some(pid) = s.podmiot_id {
            let ok: bool = self
                .conn
                .query_row("SELECT 1 FROM podmiot WHERE id=?1", params![pid], |_| {
                    Ok(true)
                })
                .unwrap_or(false);
            if ok {
                return Some(pid);
            }
        }
        for cand in [&s.domain, &s.host] {
            let d = cand.trim().trim_end_matches('.').to_lowercase();
            if d.is_empty() {
                continue;
            }
            if let Ok(pid) = self.conn.query_row(
                "SELECT podmiot_id FROM domena
                 WHERE fold(nazwa) = fold(?1) OR fold(?1) LIKE '%.' || fold(nazwa)
                 ORDER BY LENGTH(nazwa) DESC LIMIT 1",
                params![d],
                |r| r.get(0),
            ) {
                return Some(pid);
            }
        }
        let org = s.org.trim();
        if !org.is_empty() {
            if let Ok(pid) = self.conn.query_row(
                "SELECT id FROM podmiot
                 WHERE fold(nazwa) = fold(?1) OR fold(nazwa) LIKE '%' || fold(?1) || '%'
                 ORDER BY LENGTH(nazwa) LIMIT 1",
                params![org],
                |r| r.get(0),
            ) {
                return Some(pid);
            }
        }
        None
    }

    /// Zapis sygnałów Talusa (dedupe: zrodlo+ref_id). Zwraca
    /// (otrzymane, nowe, polinkowane z podmiotem).
    pub fn add_talus_events(
        &self,
        events: &[crate::talus::TalusEvent],
    ) -> Result<(usize, usize, usize), String> {
        let mut inserted = 0usize;
        let mut linked = 0usize;
        for ev in events {
            let mut ns = NewSygnal {
                ts: ev.ts,
                zrodlo: "talus".into(),
                typ: ev.typ.clone(),
                kind: ev.kind.clone(),
                host: ev.host.clone(),
                pid: ev.pid,
                comm: ev.comm.clone(),
                file: ev.file.clone(),
                score: ev.score,
                early: ev.early,
                powody: ev.powody.clone(),
                ref_id: ev.ref_id.clone(),
                podmiot_id: ev.podmiot_id,
                org: ev.org.clone(),
                domain: ev.domain.clone(),
            };
            ns.podmiot_id = self.resolve_sygnal_podmiot(&ns);
            if ns.podmiot_id.is_some() {
                linked += 1;
            }
            let changed = self
                .conn
                .execute(
                    "INSERT INTO sygnal (ts, zrodlo, typ, kind, host, pid, comm, file,
                                     score, early, powody, ref_id, podmiot_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(zrodlo, ref_id) DO NOTHING",
                    params![
                        ns.ts,
                        ns.zrodlo,
                        ns.typ,
                        ns.kind,
                        ns.host,
                        ns.pid,
                        ns.comm,
                        ns.file,
                        ns.score,
                        ns.early as i64,
                        ns.powody,
                        ns.ref_id,
                        ns.podmiot_id
                    ],
                )
                .map_err(|e| e.to_string())?;
            if changed > 0 {
                inserted += 1;
            }
        }
        let summary = format!(
            "otrzymane={}, nowe={}, polinkowane={}",
            events.len(),
            inserted,
            linked
        );
        self.log_audyt("talus", "import", &summary);
        Ok((events.len(), inserted, linked))
    }

    /// Zapis publicznych śladów osoby (idempotentnie po ref_id).
    /// Zwraca (nowe, przekazane).
    pub fn add_slady(&self, items: &[NewSlad]) -> Result<(usize, usize), String> {
        let ts = now_secs();
        let mut inserted = 0usize;
        for it in items {
            let zrodlo = if it.zrodlo.is_empty() {
                "web"
            } else {
                it.zrodlo.as_str()
            };
            let changed = self
                .conn
                .execute(
                    "INSERT INTO slad (ts, osoba, zrodlo, tytul, url, snippet, domena, ref_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(ref_id) DO NOTHING",
                    params![
                        ts,
                        it.osoba.trim(),
                        zrodlo,
                        it.tytul.trim(),
                        it.url.trim(),
                        it.snippet.trim(),
                        it.domena.trim(),
                        it.ref_id
                    ],
                )
                .map_err(|e| e.to_string())?;
            inserted += changed;
        }
        self.log_audyt(
            "osint",
            "person_search",
            &format!("wpisy={}, nowe={}", items.len(), inserted),
        );
        Ok((inserted, items.len()))
    }

    /// Publiczne ślady osoby (dopasowanie po imieniu i nazwisku, bez diakrytyków).
    pub fn slady_for(&self, osoba: &str, limit: usize) -> SqlResult<Vec<SladRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.ts, s.osoba, COALESCE(s.tytul,''), s.url, COALESCE(s.snippet,''),
                    COALESCE(s.domena,''), COALESCE(s.zrodlo,'')
             FROM slad s WHERE fold_search(s.osoba, ?1)
             ORDER BY s.ts DESC, s.id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![osoba.trim(), limit as i64], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?;
        rows.collect()
    }

    /// Wszystkie sygnały (do API/CLI): (ts, zrodlo, typ, kind, host, comm, score, powody, nazwa).
    pub fn sygnaly_list(&self, limit: usize) -> SqlResult<Vec<SygnalListRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.ts, s.zrodlo, s.typ, COALESCE(s.kind,''), COALESCE(s.host,''),
                    COALESCE(s.comm,''), COALESCE(s.score,0), COALESCE(s.powody,''),
                    COALESCE(p.nazwa,'')
             FROM sygnal s LEFT JOIN podmiot p ON p.id = s.podmiot_id
             ORDER BY s.ts DESC, s.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?;
        rows.collect()
    }

    /// Notatki podmiotu, od najnowszej: (ts, autor, tresc).
    pub fn notatki_for(&self, podmiot_id: i64) -> SqlResult<Vec<(i64, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT ts, COALESCE(autor,''), tresc FROM notatka
             WHERE podmiot_id=?1 ORDER BY ts DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![podmiot_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        rows.collect()
    }

    /// Znajdź podmiot po id albo po nazwie (fold, fragment) — do akcji CLI.
    pub fn resolve_podmiot(&self, id_or_name: &str) -> SqlResult<Option<(i64, String)>> {
        if let Ok(id) = id_or_name.trim().parse::<i64>() {
            return self
                .conn
                .query_row(
                    "SELECT id, nazwa FROM podmiot WHERE id=?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map(Some)
                .or(Ok(None));
        }
        let needle = fold_str(id_or_name.trim());
        if needle.is_empty() {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, nazwa FROM podmiot WHERE fold(nazwa) LIKE '%' || ?1 || '%'
                 ORDER BY LENGTH(nazwa) LIMIT 1",
                params![needle],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map(Some)
            .or(Ok(None))
    }

    /// Eksport dowodowy: wszystkie tabele do JSONL + manifest sha256.
    /// Zapisy w kolejności id; zwraca manifest (zapisany też do manifest.json).
    pub fn export_jsonl(&self, dir: &Path) -> Result<serde_json::Value, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tables = [
            "podmiot",
            "domena",
            "osoba",
            "przetarg",
            "interakcja",
            "wskaznik",
            "notatka",
            "sygnal",
            "slad",
            "audyt",
        ];
        let mut files = serde_json::Map::new();
        for table in tables {
            let sql = format!("SELECT * FROM {table} ORDER BY id");
            let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
            let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
            let mut lines = String::new();
            let mut count = 0usize;
            let rows = stmt
                .query_map([], |r| {
                    let mut obj = serde_json::Map::new();
                    for (i, name) in names.iter().enumerate() {
                        let v: rusqlite::types::Value = r.get(i)?;
                        let jv = match v {
                            rusqlite::types::Value::Null => serde_json::Value::Null,
                            rusqlite::types::Value::Integer(n) => serde_json::json!(n),
                            rusqlite::types::Value::Real(f) => serde_json::json!(f),
                            rusqlite::types::Value::Text(s) => serde_json::json!(s),
                            rusqlite::types::Value::Blob(b) => {
                                let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
                                serde_json::json!(hex)
                            }
                        };
                        obj.insert(name.clone(), jv);
                    }
                    Ok(serde_json::Value::Object(obj))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let v = row.map_err(|e| e.to_string())?;
                lines.push_str(&serde_json::to_string(&v).map_err(|e| e.to_string())?);
                lines.push('\n');
                count += 1;
            }
            let file = format!("{table}.jsonl");
            std::fs::write(dir.join(&file), lines.as_bytes()).map_err(|e| e.to_string())?;
            let sha = format!("{:x}", Sha256::digest(lines.as_bytes()));
            files.insert(file, serde_json::json!({ "rows": count, "sha256": sha }));
        }
        let manifest = serde_json::json!({
            "engine": "scryer-core",
            "version": env!("CARGO_PKG_VERSION"),
            "format": "scryer-jsonl-v1",
            "files": serde_json::Value::Object(files),
        });
        let manifest_str = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("manifest.json"), manifest_str.as_bytes())
            .map_err(|e| e.to_string())?;
        let msha = format!("{:x}", Sha256::digest(manifest_str.as_bytes()));
        std::fs::write(
            dir.join("manifest.sha256"),
            format!("{msha}  manifest.json\n"),
        )
        .map_err(|e| e.to_string())?;
        Ok(manifest)
    }

    /// Liczba wierszy w tabeli (do `ask stats`).
    pub fn count_table(&self, table: &str) -> SqlResult<i64> {
        // biała lista — bez interpolacji z wejścia użytkownika
        let allowed = [
            "podmiot",
            "domena",
            "osoba",
            "przetarg",
            "interakcja",
            "notatka",
            "sygnal",
            "slad",
            "audyt",
        ];
        if !allowed.contains(&table) {
            return Err(rusqlite::Error::InvalidParameterName("bad table".into()));
        }
        self.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
    }

    /// HOT podmioty z brakiem DMARC (przykładowe zapytanie decyzyjne v0.4).
    pub fn hot_bez_dmarc(&self) -> SqlResult<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.nazwa, d.nazwa FROM podmiot p
             JOIN domena d ON d.podmiot_id = p.id
             WHERE p.tier_score >= 15 AND (d.dmarc IS NULL OR d.dmarc = '')
             ORDER BY p.tier_score DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Podmioty bez kontaktu w ostatnich `days` dni (do kampanii follow-up).
    pub fn bez_kontaktu_od(&self, days: i64) -> SqlResult<Vec<String>> {
        let cutoff = now_secs() - days * 86400;
        let mut stmt = self.conn.prepare(
            "SELECT o.email FROM osoba o
             WHERE NOT EXISTS (
               SELECT 1 FROM interakcja i
               WHERE i.email = o.email AND i.ts >= ?1
             )",
        )?;
        let rows = stmt.query_map(params![cutoff], |r| r.get(0))?;
        rows.collect()
    }
}

#[derive(Debug, Clone)]
pub struct NewPodmiot {
    pub nazwa: String,
    pub nip: String,
    pub sektor: String,
    pub wojewodztwo: String,
    pub miasto: String,
    pub pop: i64,
    pub zrodla: String,
}

#[derive(Debug, Clone)]
pub struct NewInterakcja {
    pub typ: String,
    pub kierunek: String,
    pub email: String,
    pub temat: String,
    pub ts: i64,
    pub wynik: String,
    pub ref_id: String,
}

/// (ts, typ, host, score, powody) — sygnał w szczegółach podmiotu.
pub type SygnalRow = (i64, String, String, i64, String);
/// (ts, zrodlo, typ, kind, host, comm, score, powody, podmiot) — lista sygnałów.
pub type SygnalListRow = (
    i64,
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    String,
);

#[derive(Debug, Clone)]
pub struct NewSygnal {
    pub ts: i64,
    pub zrodlo: String,
    pub typ: String,
    pub kind: String,
    pub host: String,
    pub pid: i64,
    pub comm: String,
    pub file: String,
    pub score: i64,
    pub early: bool,
    pub powody: String,
    pub ref_id: String,
    pub podmiot_id: Option<i64>,
    pub org: String,
    pub domain: String,
}

/// (ts, osoba, tytul, url, snippet, domena, zrodlo) — publiczny ślad osoby.
pub type SladRow = (i64, String, String, String, String, String, String);

#[derive(Debug, Clone)]
pub struct NewSlad {
    pub osoba: String,
    pub tytul: String,
    pub url: String,
    pub snippet: String,
    pub domena: String,
    pub zrodlo: String,
    pub ref_id: String,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA temp_store = MEMORY;
PRAGMA cache_size = -16000;

CREATE TABLE IF NOT EXISTS podmiot (
  id INTEGER PRIMARY KEY,
  nazwa TEXT NOT NULL,
  nip TEXT UNIQUE,
  sektor TEXT,
  wojewodztwo TEXT,
  miasto TEXT,
  pop INTEGER DEFAULT 0,
  ksc_status TEXT DEFAULT 'nieznany',
  tier_score INTEGER DEFAULT 0,
  zrodla TEXT,
  created_ts INTEGER DEFAULT (unixepoch())
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_podmiot_nazwa_miasto
  ON podmiot(nazwa, miasto) WHERE nip IS NULL OR nip = '';

CREATE TABLE IF NOT EXISTS domena (
  id INTEGER PRIMARY KEY,
  nazwa TEXT UNIQUE NOT NULL,
  mx INTEGER DEFAULT 0,
  spf TEXT,
  dmarc TEXT,
  audyt_ts INTEGER,
  podmiot_id INTEGER NOT NULL REFERENCES podmiot(id)
);

CREATE TABLE IF NOT EXISTS osoba (
  id INTEGER PRIMARY KEY,
  email TEXT UNIQUE NOT NULL,
  rola TEXT,
  telefon TEXT,
  podmiot_id INTEGER NOT NULL REFERENCES podmiot(id)
);

CREATE TABLE IF NOT EXISTS przetarg (
  id INTEGER PRIMARY KEY,
  tytul TEXT NOT NULL,
  org TEXT,
  url TEXT UNIQUE,
  deadline TEXT,
  cpv TEXT,
  match_score INTEGER DEFAULT 0,
  status TEXT DEFAULT 'nowy',
  created_ts INTEGER DEFAULT (unixepoch())
);

CREATE TABLE IF NOT EXISTS interakcja (
  id INTEGER PRIMARY KEY,
  typ TEXT NOT NULL,
  kierunek TEXT,
  email TEXT,
  podmiot_id INTEGER REFERENCES podmiot(id),
  temat TEXT,
  ts INTEGER NOT NULL,
  wynik TEXT DEFAULT '-',
  ref_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_interakcja_email ON interakcja(email);

CREATE TABLE IF NOT EXISTS audyt (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  aktor TEXT,
  akcja TEXT NOT NULL,
  szczegoly TEXT
);

-- Notatki analityka (kinetyka: decyzje/ustalenia przypięte do podmiotu).
CREATE TABLE IF NOT EXISTS notatka (
  id INTEGER PRIMARY KEY,
  podmiot_id INTEGER NOT NULL REFERENCES podmiot(id),
  ts INTEGER NOT NULL,
  autor TEXT,
  tresc TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notatka_podmiot ON notatka(podmiot_id);
CREATE INDEX IF NOT EXISTS idx_notatka_ts ON notatka(ts DESC);

-- Sygnały z zewnętrznych sensorów (Talus EDR, webhooki); dedupe po ref_id.
CREATE TABLE IF NOT EXISTS sygnal (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  zrodlo TEXT NOT NULL DEFAULT 'talus',
  typ TEXT NOT NULL DEFAULT 'alert',
  kind TEXT DEFAULT '',
  host TEXT DEFAULT '',
  pid INTEGER DEFAULT 0,
  comm TEXT DEFAULT '',
  file TEXT DEFAULT '',
  score INTEGER DEFAULT 0,
  early INTEGER DEFAULT 0,
  powody TEXT DEFAULT '',
  ref_id TEXT NOT NULL,
  podmiot_id INTEGER REFERENCES podmiot(id),
  created_ts INTEGER DEFAULT (unixepoch()),
  UNIQUE(zrodlo, ref_id)
);
CREATE INDEX IF NOT EXISTS idx_sygnal_podmiot ON sygnal(podmiot_id);
CREATE INDEX IF NOT EXISTS idx_sygnal_ts ON sygnal(ts DESC);

-- Publiczne ślady osoby (OSINT z otwartych źródeł); dedupe po ref_id.
CREATE TABLE IF NOT EXISTS slad (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  osoba TEXT NOT NULL,
  zrodlo TEXT NOT NULL DEFAULT 'web',
  tytul TEXT DEFAULT '',
  url TEXT NOT NULL,
  snippet TEXT DEFAULT '',
  domena TEXT DEFAULT '',
  ref_id TEXT UNIQUE NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_slad_osoba ON slad(osoba);
CREATE INDEX IF NOT EXISTS idx_slad_ts ON slad(ts DESC);

-- Wskaźniki infrastruktury (pasywny DNS): IP/MX/NS obserwowane dla domeny.
-- Podstawa inference "wspólna infra" (dwa podmioty na tym samym MX/NS/IP).
CREATE TABLE IF NOT EXISTS wskaznik (
  id INTEGER PRIMARY KEY,
  typ TEXT NOT NULL,            -- 'ip' | 'mx' | 'ns'
  wartosc TEXT NOT NULL,
  domena_id INTEGER NOT NULL REFERENCES domena(id),
  zobaczono_ts INTEGER DEFAULT (unixepoch()),
  UNIQUE(typ, wartosc, domena_id)
);
CREATE INDEX IF NOT EXISTS idx_wskaznik_val ON wskaznik(typ, wartosc);

-- Indeksy pod dashboard TUI i zapytania decyzyjne (join po podmiot_id,
-- sort po score/ts, kolejka recon).
CREATE INDEX IF NOT EXISTS idx_podmiot_tier ON podmiot(tier_score DESC);
CREATE INDEX IF NOT EXISTS idx_domena_podmiot ON domena(podmiot_id);
CREATE INDEX IF NOT EXISTS idx_osoba_podmiot ON osoba(podmiot_id);
CREATE INDEX IF NOT EXISTS idx_interakcja_podmiot ON interakcja(podmiot_id);
CREATE INDEX IF NOT EXISTS idx_interakcja_ts ON interakcja(ts DESC);
CREATE INDEX IF NOT EXISTS idx_przetarg_score ON przetarg(match_score DESC);
CREATE INDEX IF NOT EXISTS idx_przetarg_deadline ON przetarg(deadline);
CREATE INDEX IF NOT EXISTS idx_audyt_ts ON audyt(ts DESC);
CREATE INDEX IF NOT EXISTS idx_wskaznik_domena ON wskaznik(domena_id);
"#;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// ASCII-fold + lowercase: ł→l, ó→o itd. Dla wyszukiwania bez diakrytyków.
fn fold_search(s: &str) -> String {
    fold_str(s)
}

/// Publiczny fold (używa też intel/server) — ł→l, ó→o, lower.
pub fn fold_str(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ą' | 'Ą' => 'a',
            'ć' | 'Ć' => 'c',
            'ę' | 'Ę' => 'e',
            'ł' | 'Ł' => 'l',
            'ń' | 'Ń' => 'n',
            'ó' | 'Ó' => 'o',
            'ś' | 'Ś' => 's',
            'ź' | 'Ź' | 'ż' | 'Ż' => 'z',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

impl Ontology {
    /// Backfill tier_score dla wszystkich podmiotow wg regul kampanii:
    /// waga sektora (Health 10/Water 9/Energy 9/Medtech 7/Admin 6/Other 3)
    /// +3 kontakt z wlasnej domeny (email istnieje, nie freemail)
    /// +3 instytucjonalny (kliniczny/uniwersytecki/wojskowy/MSWiA/onkolog/instytut)
    /// +2 wojewodztwo zachodniopomorskie, -4 freemail.
    /// Idempotentny; zwraca (updated, hot, warm, cold).
    pub fn backfill_tier_scores(&self) -> (usize, usize, usize, usize) {
        type PodmiotRow = (i64, Option<String>, Option<String>, Option<String>);
        let rows: Vec<PodmiotRow> = self
            .conn
            .prepare(
                "SELECT p.id, p.nazwa, p.sektor, p.wojewodztwo
                 FROM podmiot p",
            )
            .expect("select podmiot")
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .expect("query podmiot")
            .filter_map(|r| r.ok())
            .collect();

        // kontakt z wlasnej domeny istnieje? (osoba.email na domenie podmiotu, nie freemail)
        let has_own_contact = |pid: i64| -> bool {
            self.conn
                .query_row(
                    "SELECT COUNT(*) FROM osoba o
                     JOIN podmiot p ON p.id = o.podmiot_id
                     WHERE o.podmiot_id = ?1 AND o.email IS NOT NULL AND o.email != ''",
                    [pid],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0)
                > 0
        };
        let is_freemail = |email: &str| -> bool {
            let dom = email.split('@').nth(1).unwrap_or("").to_lowercase();
            const FREE: [&str; 14] = [
                "wp.pl",
                "op.pl",
                "onet.pl",
                "interia.pl",
                "gmail.com",
                "o2.pl",
                "vp.pl",
                "poczta.onet.pl",
                "poczta.fm",
                "tlen.pl",
                "go2.pl",
                "hotmail.com",
                "yahoo.com",
                "neostrada.pl",
            ];
            FREE.contains(&dom.as_str())
        };
        let contact_is_freemail = |pid: i64| -> bool {
            self.conn
                .query_row(
                    "SELECT o.email FROM osoba o WHERE o.podmiot_id = ?1 AND o.email IS NOT NULL AND o.email != '' LIMIT 1",
                    [pid],
                    |r| r.get::<_, String>(0),
                )
                .map(|e| is_freemail(&e))
                .unwrap_or(false)
        };

        let mut updated = 0usize;
        let mut hot = 0usize;
        let mut warm = 0usize;
        let mut cold = 0usize;
        for (pid, nazwa, sektor, woj) in &rows {
            let mut s: i64 = match sektor
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_lowercase()
                .as_str()
            {
                "zdrowie" | "health" | "szpital" | "szpitale" => 10,
                "woda" | "water" | "zwik" | "wodociagi" | "wodociągi" => 9,
                "energia" | "energy" | "ot" | "energetyka" => 9,
                "medtech" | "medsoft" | "med" => 7,
                "admin" | "public" | "urzad" | "urząd" | "gmina" => 6,
                _ => 3,
            };
            let nazwa_l = nazwa.as_deref().unwrap_or("").to_lowercase();
            if [
                "klinicz",
                "uniwersyteck",
                "wojewódzk",
                "wojewodzk",
                "wojskow",
                "mswia",
                "onkolog",
                "instytut",
            ]
            .iter()
            .any(|k| nazwa_l.contains(k))
            {
                s += 3;
            }
            if woj
                .as_deref()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("zachodniopomorskie")
            {
                s += 2;
            }
            if has_own_contact(*pid) {
                s += 3;
                if contact_is_freemail(*pid) {
                    s -= 4;
                }
            }
            // Talus EDR: incydent na hoście podmiotu = pilny sygnał (++urgency).
            let (alerts, max_alert): (i64, i64) = self
                .conn
                .query_row(
                    "SELECT COUNT(*), COALESCE(MAX(score),0) FROM sygnal
                     WHERE zrodlo='talus' AND typ='alert' AND podmiot_id=?1",
                    [pid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap_or((0, 0));
            if alerts > 0 {
                s += if max_alert >= 65 { 4 } else { 2 };
            }
            let tier = if s >= 15 {
                "HOT"
            } else if s >= 10 {
                "WARM"
            } else {
                "COLD"
            };
            match tier {
                "HOT" => hot += 1,
                "WARM" => warm += 1,
                _ => cold += 1,
            }
            let _ = self.conn.execute(
                "UPDATE podmiot SET tier_score = ?2 WHERE id = ?1",
                params![pid, s],
            );
            updated += 1;
        }
        self.log_audyt(
            "cli",
            "score-db",
            &format!(
                "backfill tier_score: {updated} podmiotow (HOT={hot} WARM={warm} COLD={cold})"
            ),
        );
        (updated, hot, warm, cold)
    }

    /// Domeny z ontologii do bulk recon: (domena, podmiot_id, juz ma dmarc).
    /// Sortowane: najpierw domeny podmiotow HOT (najwyzszy tier_score), potem reszta.
    pub fn domeny_do_recon(&self, limit: usize) -> SqlResult<Vec<(String, Option<i64>, bool)>> {
        self.conn
            .prepare(
                "SELECT d.nazwa, p.id,
                        (d.dmarc IS NOT NULL AND d.dmarc != '') AS ma_dmarc
                 FROM domena d
                 LEFT JOIN podmiot p ON p.id = d.podmiot_id
                 ORDER BY COALESCE(p.tier_score, 0) DESC, d.nazwa
                 LIMIT ?1",
            )
            .expect("select domeny")
            .query_map([limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)? != 0,
                ))
            })
            .expect("query domeny")
            .collect()
    }

    /// Zapis wyniku bulk recon do domeny (+ fingerprint dostawcy MX).
    pub fn zapisz_recon_mail(
        &self,
        domena: &str,
        mx: bool,
        mx_provider: &str,
        spf: Option<&str>,
        dmarc: Option<&str>,
    ) {
        self.set_domena_mail(domena, spf, dmarc);
        let _ = self.conn.execute(
            "UPDATE domena SET mx = ?2 WHERE nazwa = ?1",
            params![domena, mx],
        );
        let _ = self.conn.execute(
            "UPDATE domena SET mx_provider = ?2 WHERE nazwa = ?1",
            params![domena, mx_provider],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_search_folduje_polskie_znaki() {
        let o = Ontology::open_memory().unwrap();
        o.register_sql_functions();
        let v: bool = o
            .conn
            .query_row("SELECT fold_search('Kraków', 'krakow')", [], |r| r.get(0))
            .unwrap();
        assert!(v, "krakow ma znalezc Kraków");
    }

    #[test]
    fn open_memory_tworzy_schemat() {
        let o = Ontology::open_memory().unwrap();
        let n: i64 = o
            .conn
            .query_row("SELECT COUNT(*) FROM podmiot", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn upsert_podmiot_nip_idempotentny() {
        let o = Ontology::open_memory().unwrap();
        let p = NewPodmiot {
            nazwa: "ZWiK Szczecin".into(),
            nip: "8512624854".into(),
            sektor: "water".into(),
            wojewodztwo: "zachodniopomorskie".into(),
            miasto: "Szczecin".into(),
            pop: 391_000,
            zrodla: "test".into(),
        };
        let a = o.upsert_podmiot(&p).unwrap();
        let b = o.upsert_podmiot(&p).unwrap();
        assert_eq!(a, b, "ten sam NIP = ten sam podmiot");
    }

    #[test]
    fn interakcja_suppression_i_bez_kontaktu() {
        let o = Ontology::open_memory().unwrap();
        let pid = o
            .upsert_podmiot(&NewPodmiot {
                nazwa: "USK Opole".into(),
                nip: String::new(),
                sektor: "health".into(),
                wojewodztwo: "opolskie".into(),
                miasto: "Opole".into(),
                pop: 120_000,
                zrodla: "test".into(),
            })
            .unwrap();
        o.upsert_domena("usk.opole.pl", true, pid).unwrap();
        o.upsert_osoba_email("centrum@usk.opole.pl", "kontakt", pid)
            .unwrap();

        assert!(!o.is_suppressed("centrum@usk.opole.pl").unwrap());
        o.log_interakcja(&NewInterakcja {
            typ: "email_sent".into(),
            kierunek: "out".into(),
            email: "centrum@usk.opole.pl".into(),
            temat: "KSC".into(),
            ts: now_secs(),
            wynik: "-".into(),
            ref_id: "resend:abc".into(),
        })
        .unwrap();
        assert!(o.is_suppressed("centrum@usk.opole.pl").unwrap());

        let bez = o.bez_kontaktu_od(30).unwrap();
        assert!(!bez.iter().any(|e| e == "centrum@usk.opole.pl"));
    }

    #[test]
    fn podmiot_by_email_dopasowuje_subdomene() {
        let o = Ontology::open_memory().unwrap();
        let pid = o
            .upsert_podmiot(&NewPodmiot {
                nazwa: "Wodociagi Krakow".into(),
                nip: String::new(),
                sektor: "water".into(),
                wojewodztwo: "malopolskie".into(),
                miasto: "Krakow".into(),
                pop: 800_000,
                zrodla: "test".into(),
            })
            .unwrap();
        o.upsert_domena("wodociagi.krakow.pl", true, pid).unwrap();
        let got = o.podmiot_by_email("biuro@wodociagi.krakow.pl").unwrap();
        assert_eq!(got, Some(pid));
    }

    #[test]
    fn notatka_resolve_podmiotu_i_eksport_jsonl() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[{"org":"ZWiK Police","email":"a@zwik.police.pl","sector":"wodociagi","source":"t"}]}"#,
        )
        .unwrap();
        let (pid, nazwa) = o.resolve_podmiot("zwik").unwrap().unwrap();
        assert_eq!(nazwa, "ZWiK Police");
        o.add_notatka(pid, "analityk", "Spotkanie: wola pilota w Q1")
            .unwrap();
        let n = o.notatki_for(pid).unwrap();
        assert_eq!(n.len(), 1);
        assert!(!n[0].2.is_empty());
        assert!(o.resolve_podmiot("999999").unwrap().is_none());

        let dir = std::env::temp_dir().join(format!("scryer-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = o.export_jsonl(&dir).unwrap();
        assert_eq!(manifest["format"], "scryer-jsonl-v1");
        assert_eq!(manifest["files"]["podmiot.jsonl"]["rows"], 1);
        assert_eq!(manifest["files"]["notatka.jsonl"]["rows"], 1);
        let sha = manifest["files"]["podmiot.jsonl"]["sha256"]
            .as_str()
            .unwrap();
        assert_eq!(sha.len(), 64);
        assert!(dir.join("podmiot.jsonl").exists());
        assert!(dir.join("manifest.json").exists());
        assert!(dir.join("manifest.sha256").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slady_osoby_dedupe_i_fold() {
        let o = Ontology::open_memory().unwrap();
        let item = NewSlad {
            osoba: "Jan Kowalski".into(),
            tytul: "Profil".into(),
            url: "https://example.pl/jan".into(),
            snippet: "publiczny ślad".into(),
            domena: "example.pl".into(),
            zrodlo: "web".into(),
            ref_id: "jan kowalski|https://example.pl/jan".into(),
        };
        assert_eq!(o.add_slady(std::slice::from_ref(&item)).unwrap(), (1, 1));
        assert_eq!(o.add_slady(&[item]).unwrap(), (0, 1), "dedupe po ref_id");
        assert_eq!(o.slady_for("Jan Kowalski", 10).unwrap().len(), 1);
        assert_eq!(
            o.slady_for("jan kowalski", 10).unwrap().len(),
            1,
            "fold bez diakrytyków/wielkości"
        );
        assert_eq!(o.count_table("slad").unwrap(), 1);
    }

    #[test]
    fn bip_podmiot_i_bonus_talus_w_scoringu() {
        let o = Ontology::open_memory().unwrap();
        let a = o
            .ensure_podmiot_from_bip(
                "Szpital Powiatowy",
                "kontakt@szpital.pl",
                "https://bip.szpital.pl/",
                "Szczecin",
                "szpital",
                "+48 11 222 33 44",
            )
            .unwrap();
        let b = o
            .ensure_podmiot_from_bip(
                "Szpital Powiatowy",
                "kontakt@szpital.pl",
                "https://bip.szpital.pl/",
                "Szczecin",
                "szpital",
                "+48 11 222 33 44",
            )
            .unwrap();
        assert_eq!(a, b, "BIP idempotentny");
        assert!(o.podmiot_by_email("kontakt@szpital.pl").unwrap().is_some());
        let raw = r#"[{"ts":"2026-12-19T14:00:00Z","type":"alert","pid":7,"comm":"enc","opens":10,"score":80,"reasons":["marker"],"host":"mail.szpital.pl"}]"#;
        let ev = crate::talus::parse_events(raw, false).unwrap();
        let (_, ins, linked) = o.add_talus_events(&ev).unwrap();
        assert_eq!((ins, linked), (1, 1));
        let (updated, hot, _, _) = o.backfill_tier_scores();
        assert_eq!(updated, 1);
        assert_eq!(hot, 1, "szpital 10 + kontakt 3 + alert Talus 4 = 17 (HOT)");
    }

    #[test]
    fn import_bzp_json_i_pusty_url_nie_zlepia_ogloszen() {
        let o = Ontology::open_memory().unwrap();
        let raw = r#"[{"tytul":"Dostawa SIEM","organizator":"ZWiK X","cpv":"72260000-6"},
                      {"tytul":"Remont parkingu","organizator":"Urzad Miasta","cpv":"45210000"}]"#;
        assert_eq!(o.import_bzp_json(raw).unwrap(), 2);
        assert_eq!(
            o.import_bzp_json(raw).unwrap(),
            2,
            "ponowny import = ta sama liczba"
        );
        let n: i64 = o
            .conn
            .query_row("SELECT COUNT(*) FROM przetarg", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2, "brak duplikatów i brak zlepiania pustych URL");
        let score: i64 = o
            .conn
            .query_row(
                "SELECT match_score FROM przetarg WHERE tytul='Dostawa SIEM'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(score >= 15, "SIEM + ZWiK + CPV72 = HOT, score={score}");
    }

    #[test]
    fn import_leads_json_wczytuje_seed() {
        let o = Ontology::open_memory().unwrap();
        let raw = r#"{"leads":[
            {"org":"ZWiK Lodz","email":"bok@zwik.lodz.pl","domain":"zwik.lodz.pl",
             "sector":"wodociagi","voivodeship":"lodzkie","city":"Lodz","pop":650000,"source":"test"}
        ]}"#;
        let n = o.import_leads_json(raw).unwrap();
        assert_eq!(n, 1);
        let got = o.podmiot_by_email("bok@zwik.lodz.pl").unwrap();
        assert!(got.is_some());
    }
}
