//! query — v0.7: mini-język zapytań decyzyjnych po ontologii.
//!
//! Gramatyka (deterministyczna, bez LLM; audit-ready):
//!   <obiekt>[filtr1,filtr2...] [<obiekt2>[...]] [!<obiekt2>[...]] [limit N]
//! Obiekty: podmioty | domeny | osoby | przetargi | interakcje | notatki | sygnaly
//! Filtry:  klucz=wartość | klucz>liczba | klucz<liczba | klucz~fragment
//!          klucz>=liczba | klucz<=liczba | wildcard: cpv=72*
//!          szukaj=fraza — pełnotekstowo po wszystkich polach obiektu
//!          (bez polskich znaków: "krakow" znajdzie "Kraków")
//!          podmioty: tier=HOT|WARM|COLD ; domeny: dmarc=brak, spf=brak
//!          interakcje: since=30d (od N dni wstecz)
//! Kolejne człony zawężają (AND) pierwszy: pozytywny = "ma powiązany obiekt",
//! negacja (! lub -) = "bez żadnego takiego obiektu".
//!
//! Przykłady:
//!   podmioty[sektor=water,pop>100000] !interakcje[email_sent,since=30d]
//!   podmioty[tier=HOT] domeny[dmarc=brak] limit 30
//!   przetargi[cpv=72*,status=nowy]
//!   osoby[szukaj=zwik] podmioty[sektor=wodociagi]

use crate::ontology::Ontology;

#[derive(Debug, PartialEq)]
pub struct Filter {
    pub key: String,
    pub op: char,        // '=', '>', '<', '~'
    pub inclusive: bool, // >= / <=
    pub val: String,
}

#[derive(Debug, PartialEq)]
pub struct Term {
    pub negated: bool,
    pub object: String, // podmioty|domeny|przetargi|interakcje
    pub filters: Vec<Filter>,
}

#[derive(Debug, PartialEq)]
pub struct Query {
    pub terms: Vec<Term>,
    pub limit: usize,
}

pub fn parse(q: &str) -> Result<Query, String> {
    let q = q.trim();
    let mut limit = 30usize;
    let mut body = q;
    if let Some(pos) = q.to_lowercase().rfind("limit ") {
        let num = q[pos + 6..].trim();
        limit = num.parse().map_err(|_| format!("invalid limit: {num}"))?;
        body = &q[..pos];
    }

    let mut terms = Vec::new();
    for token in split_terms(body)? {
        let raw = token.as_str();
        let (negated, raw) =
            if let Some(r) = raw.strip_prefix('!').or_else(|| raw.strip_prefix('-')) {
                (true, r)
            } else {
                (false, raw)
            };
        let (obj, filters_str) = match raw.split_once('[') {
            Some((o, rest)) => {
                let f = rest
                    .strip_suffix(']')
                    .ok_or_else(|| format!("missing ] in: {raw}"))?;
                (o, f)
            }
            None => (raw, ""),
        };
        let obj = normalize_object(obj);
        let mut filters = Vec::new();
        if !filters_str.is_empty() {
            for f in filters_str.split(',') {
                let (key, op, inclusive, val) = if let Some((k, v)) = f.split_once(">=") {
                    (k, '>', true, v)
                } else if let Some((k, v)) = f.split_once("<=") {
                    (k, '<', true, v)
                } else if let Some((k, v)) = f.split_once('~') {
                    (k, '~', false, v)
                } else if let Some((k, v)) = f.split_once('=') {
                    (k, '=', false, v)
                } else if let Some((k, v)) = f.split_once('>') {
                    (k, '>', false, v)
                } else if let Some((k, v)) = f.split_once('<') {
                    (k, '<', false, v)
                } else {
                    // filtr bez operatora: "email_sent" == typ=email_sent (skrót)
                    let val = unquote(f);
                    if val.is_empty() || val.chars().any(char::is_whitespace) {
                        return Err(format!("missing operator in filter: {}", f.trim()));
                    }
                    filters.push(Filter {
                        key: normalize_key(&obj, "typ"),
                        op: '=',
                        inclusive: false,
                        val,
                    });
                    continue;
                };
                filters.push(Filter {
                    key: normalize_key(&obj, key),
                    op,
                    inclusive,
                    val: unquote(val),
                });
            }
        }
        terms.push(Term {
            negated,
            object: obj,
            filters,
        });
    }
    if terms.is_empty() {
        return Err("empty query".into());
    }
    Ok(Query { terms, limit })
}

/// Podziel zapytanie na człony: spacje wewnątrz `[...]` i cudzysłowów nie
/// rozdzielają ("podmioty[nazwa~\"zwik police\"]" = jeden człon).
fn split_terms(body: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut depth = 0i32;
    for c in body.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(c);
            }
            '[' if !in_quotes => {
                depth += 1;
                cur.push(c);
            }
            ']' if !in_quotes => {
                depth -= 1;
                cur.push(c);
            }
            c if c.is_whitespace() && !in_quotes && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if in_quotes {
        return Err("unterminated quote".into());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

/// English-first nazwy obiektów; polskie aliasy zostają dla zgodności.
fn normalize_object(obj: &str) -> String {
    match obj.trim().to_lowercase().as_str() {
        "entity" | "entities" | "org" | "orgs" | "organization" | "organizations" | "podmiot"
        | "podmioty" => "podmioty",
        "domain" | "domains" | "domena" | "domeny" => "domeny",
        "person" | "persons" | "people" | "osoba" | "osoby" => "osoby",
        "tender" | "tenders" | "przetarg" | "przetargi" => "przetargi",
        "interaction" | "interactions" | "interakcja" | "interakcje" => "interakcje",
        "note" | "notes" | "notatka" | "notatki" => "notatki",
        "signal" | "signals" | "sygnal" | "sygnaly" => "sygnaly",
        "trace" | "traces" | "slad" | "slady" => "slady",
        other => other,
    }
    .to_string()
}

/// English-first nazwy filtrów per obiekt → wewnętrzne klucze (polskie aliasy też).
fn normalize_key(object: &str, key: &str) -> String {
    let k = key.trim().to_lowercase();
    let mapped = match (object, k.as_str()) {
        (_, "search" | "q" | "szukaj") => "szukaj",
        (_, "since" | "od") => "since",
        ("podmioty", "sector" | "sektor") => "sektor",
        ("podmioty", "province" | "region" | "voivodeship" | "wojewodztwo") => "wojewodztwo",
        ("podmioty", "city" | "miasto") => "miasto",
        ("podmioty", "name" | "nazwa") => "nazwa",
        ("podmioty", "description" | "opis") => "opis",
        ("podmioty", "population" | "pop") => "pop",
        ("podmioty", "ksc" | "ksc_status") => "ksc",
        ("podmioty", "tier") => "tier",
        ("domeny", "name" | "nazwa" | "domain" | "domena") => "nazwa",
        ("domeny", "entity" | "org" | "organization" | "podmiot" | "owner") => "podmiot",
        ("domeny", "dmarc") => "dmarc",
        ("domeny", "spf") => "spf",
        ("domeny", "mx" | "has_mx") => "mx",
        ("osoby", "email" | "e-mail") => "email",
        ("osoby", "role" | "rola" | "position") => "rola",
        ("osoby", "phone" | "telefon") => "telefon",
        ("osoby", "entity" | "org" | "company" | "organization" | "podmiot" | "nazwa") => "podmiot",
        ("przetargi", "status") => "status",
        ("przetargi", "cpv") => "cpv",
        ("przetargi", "buyer" | "org" | "organization" | "zamawiajacy") => "org",
        ("przetargi", "title" | "tytul") => "tytul",
        ("przetargi", "match" | "score") => "match",
        ("interakcje", "type" | "typ" | "kind") => "typ",
        ("interakcje", "result" | "wynik") => "wynik",
        ("interakcje", "direction" | "kierunek") => "kierunek",
        ("interakcje", "email") => "email",
        ("interakcje", "subject" | "temat" | "title") => "temat",
        ("notatki", "content" | "text" | "body" | "tresc" | "tekst") => "tresc",
        ("notatki", "author" | "autor") => "autor",
        ("notatki", "entity" | "podmiot" | "nazwa") => "podmiot",
        ("sygnaly", "type" | "typ") => "typ",
        ("sygnaly", "kind") => "kind",
        ("sygnaly", "host") => "host",
        ("sygnaly", "comm") => "comm",
        ("sygnaly", "file") => "file",
        ("sygnaly", "reasons" | "powody") => "powody",
        ("sygnaly", "score" | "match") => "score",
        ("sygnaly", "entity" | "podmiot" | "nazwa") => "podmiot",
        ("slady", "person" | "osoba" | "name" | "nazwa") => "osoba",
        ("slady", "domain" | "domena") => "domena",
        ("slady", "title" | "tytul") => "tytul",
        ("slady", "url") => "url",
        ("slady", "snippet" | "fragment") => "snippet",
        ("slady", "source" | "zrodlo") => "zrodlo",
        (_, other) => other,
    };
    mapped.to_string()
}

/// Mapowanie filtrów na warunki SQL per obiekt (biała lista kolumn!).
fn where_for(
    object: &str,
    filters: &[Filter],
    offset: usize,
) -> Result<(String, Vec<String>), String> {
    let mut conds: Vec<String> = Vec::new();
    let mut vals: Vec<String> = Vec::new();
    for f in filters.iter() {
        let p = format!("?{}", vals.len() + 1 + offset);
        // Pełnotekstowe wyszukiwanie w całym obiekcie (fold: bez diakrytyków).
        if f.key == "szukaj" && matches!(f.op, '=' | '~') {
            let cond = match object {
                "podmioty" => format!(
                    "(fold_search(p.nazwa,{p}) OR fold_search(COALESCE(p.miasto,''),{p}) \
                     OR fold_search(COALESCE(p.wojewodztwo,''),{p}) \
                     OR fold_search(COALESCE(p.nip,''),{p}) \
                     OR fold_search(COALESCE(p.sektor,''),{p}) \
                     OR fold_search(COALESCE(p.opis,''),{p}) \
                     OR EXISTS (SELECT 1 FROM osoba o WHERE o.podmiot_id=p.id \
                           AND (fold_search(o.email,{p}) OR fold_search(COALESCE(o.rola,''),{p}) \
                                OR fold_search(COALESCE(o.telefon,''),{p}))) \
                     OR EXISTS (SELECT 1 FROM domena d WHERE d.podmiot_id=p.id \
                           AND (fold_search(d.nazwa,{p}) OR fold_search(COALESCE(d.dmarc,''),{p}) \
                                OR fold_search(COALESCE(d.spf,''),{p}))) \
                     OR EXISTS (SELECT 1 FROM notatka n WHERE n.podmiot_id=p.id \
                           AND fold_search(n.tresc,{p})) \
                     OR EXISTS (SELECT 1 FROM sygnal s WHERE s.podmiot_id=p.id \
                           AND (fold_search(COALESCE(s.host,''),{p}) OR fold_search(COALESCE(s.powody,''),{p}) \
                                OR fold_search(COALESCE(s.comm,''),{p}))))"
                ),
                "domeny" => format!(
                    "(fold_search(d.nazwa,{p}) OR fold_search(COALESCE(d.dmarc,''),{p}) \
                     OR fold_search(COALESCE(d.spf,''),{p}) \
                     OR EXISTS (SELECT 1 FROM podmiot p2 WHERE p2.id=d.podmiot_id \
                           AND (fold_search(p2.nazwa,{p}) OR fold_search(COALESCE(p2.miasto,''),{p}))))"
                ),
                "osoby" => format!(
                    "(fold_search(o.email,{p}) OR fold_search(COALESCE(o.rola,''),{p}) \
                     OR fold_search(COALESCE(o.telefon,''),{p}) OR fold_search(p.nazwa,{p}))"
                ),
                "przetargi" => format!(
                    "(fold_search(t.tytul,{p}) OR fold_search(COALESCE(t.org,''),{p}) \
                     OR fold_search(COALESCE(t.cpv,''),{p}) \
                     OR fold_search(COALESCE(t.url,''),{p}))"
                ),
                "interakcje" => format!(
                    "(fold_search(COALESCE(i.email,''),{p}) OR fold_search(COALESCE(i.temat,''),{p}) \
                     OR fold_search(COALESCE(i.typ,''),{p}) OR fold_search(COALESCE(i.wynik,''),{p}) \
                     OR fold_search(COALESCE(i.ref_id,''),{p}))"
                ),
                "notatki" => format!(
                    "(fold_search(n.tresc,{p}) OR fold_search(COALESCE(n.autor,''),{p}) \
                     OR fold_search(p.nazwa,{p}))"
                ),
                "sygnaly" => format!(
                    "(fold_search(COALESCE(s.host,''),{p}) OR fold_search(COALESCE(s.comm,''),{p}) \
                     OR fold_search(COALESCE(s.kind,''),{p}) OR fold_search(COALESCE(s.powody,''),{p}) \
                     OR fold_search(COALESCE(s.file,''),{p}) OR fold_search(COALESCE(p.nazwa,''),{p}))"
                ),
                "slady" => format!(
                    "(fold_search(s.osoba,{p}) OR fold_search(COALESCE(s.tytul,''),{p}) \
                     OR fold_search(s.url,{p}) OR fold_search(COALESCE(s.snippet,''),{p}) \
                     OR fold_search(COALESCE(s.domena,''),{p}))"
                ),
                other => return Err(format!("unknown object: {other}")),
            };
            conds.push(cond);
            vals.push(f.val.clone());
            continue;
        }
        // Warunki specjalne (bez parametryzacji / z logiką złożoną).
        match (object, f.key.as_str(), f.op) {
            ("interakcje", "since", '=') => {
                let digits: String = f.val.chars().take_while(|c| c.is_ascii_digit()).collect();
                let days: i64 = digits
                    .parse()
                    .map_err(|_| format!("invalid since format: {} (e.g. since=30d)", f.val))?;
                conds.push(format!("i.ts >= unixepoch() - {}", days * 86400));
                continue;
            }
            ("notatki", "since", '=') => {
                let digits: String = f.val.chars().take_while(|c| c.is_ascii_digit()).collect();
                let days: i64 = digits
                    .parse()
                    .map_err(|_| format!("invalid since format: {} (e.g. since=30d)", f.val))?;
                conds.push(format!("n.ts >= unixepoch() - {}", days * 86400));
                continue;
            }
            ("sygnaly", "since", '=') => {
                let digits: String = f.val.chars().take_while(|c| c.is_ascii_digit()).collect();
                let days: i64 = digits
                    .parse()
                    .map_err(|_| format!("invalid since format: {} (e.g. since=30d)", f.val))?;
                conds.push(format!("s.ts >= unixepoch() - {}", days * 86400));
                continue;
            }
            ("slady", "since", '=') => {
                let digits: String = f.val.chars().take_while(|c| c.is_ascii_digit()).collect();
                let days: i64 = digits
                    .parse()
                    .map_err(|_| format!("invalid since format: {} (e.g. since=30d)", f.val))?;
                conds.push(format!("s.ts >= unixepoch() - {}", days * 86400));
                continue;
            }
            ("podmioty", "tier", '=') => {
                let cond = match f.val.to_ascii_uppercase().as_str() {
                    "HOT" => "p.tier_score >= 15",
                    "WARM" => "(p.tier_score >= 10 AND p.tier_score < 15)",
                    "COLD" => "p.tier_score < 10",
                    _ => return Err(format!("invalid tier: {} (HOT|WARM|COLD)", f.val)),
                };
                conds.push(cond.into());
                continue;
            }
            ("domeny", "dmarc" | "spf", '=')
                if matches!(f.val.to_lowercase().as_str(), "brak" | "none" | "") =>
            {
                let col = if f.key == "dmarc" { "d.dmarc" } else { "d.spf" };
                conds.push(format!("({col} IS NULL OR {col} = '')"));
                continue;
            }
            _ => {}
        }
        let (col, sql_op, text) = match (object, f.key.as_str(), f.op) {
            ("podmioty", "sektor", '=' | '~') => ("p.sektor", op_sql(f), true),
            ("podmioty", "wojewodztwo", '=' | '~') => ("p.wojewodztwo", op_sql(f), true),
            ("podmioty", "miasto", '=' | '~') => ("p.miasto", op_sql(f), true),
            ("podmioty", "nazwa", '=' | '~') => ("p.nazwa", op_sql(f), true),
            ("podmioty", "nip", '=') => ("p.nip", "=", true),
            ("podmioty", "opis", '=' | '~') => ("p.opis", op_sql(f), true),
            ("podmioty", "pop", '=' | '>' | '<') => ("p.pop", num_sql(f), false),
            ("podmioty", "ksc", '=') => ("p.ksc_status", "=", true),
            ("domeny", "nazwa", '=' | '~') => ("d.nazwa", op_sql(f), true),
            ("domeny", "dmarc", '=' | '~') => ("d.dmarc", op_sql(f), true),
            ("domeny", "spf", '=' | '~') => ("d.spf", op_sql(f), true),
            ("domeny", "mx", '=' | '>') => ("d.mx", num_sql(f), false),
            ("domeny", "podmiot" | "org", '=' | '~') => ("p.nazwa", op_sql(f), true),
            ("osoby", "email", '=' | '~') => ("o.email", op_sql(f), true),
            ("osoby", "rola", '=' | '~') => ("o.rola", op_sql(f), true),
            ("osoby", "telefon", '=' | '~') => ("o.telefon", op_sql(f), true),
            ("osoby", "podmiot" | "nazwa", '=' | '~') => ("p.nazwa", op_sql(f), true),
            ("przetargi", "status", '=') => ("t.status", "=", true),
            ("przetargi", "cpv", '=' | '~') => ("t.cpv", op_sql(f), true),
            ("przetargi", "org", '=' | '~') => ("t.org", op_sql(f), true),
            ("przetargi", "tytul", '=' | '~') => ("t.tytul", op_sql(f), true),
            ("przetargi", "match", '=' | '>' | '<') => ("t.match_score", num_sql(f), false),
            ("interakcje", "typ", '=') => ("i.typ", "=", true),
            ("interakcje", "wynik", '=') => ("i.wynik", "=", true),
            ("interakcje", "kierunek", '=') => ("i.kierunek", "=", true),
            ("interakcje", "email", '=' | '~') => ("i.email", op_sql(f), true),
            ("interakcje", "temat", '=' | '~') => ("i.temat", op_sql(f), true),
            ("notatki", "tresc" | "tekst", '=' | '~') => ("n.tresc", op_sql(f), true),
            ("notatki", "autor", '=' | '~') => ("n.autor", op_sql(f), true),
            ("notatki", "podmiot" | "nazwa", '=' | '~') => ("p.nazwa", op_sql(f), true),
            ("sygnaly", "typ", '=') => ("s.typ", "=", true),
            ("sygnaly", "kind", '=' | '~') => ("s.kind", op_sql(f), true),
            ("sygnaly", "host", '=' | '~') => ("s.host", op_sql(f), true),
            ("sygnaly", "comm", '=' | '~') => ("s.comm", op_sql(f), true),
            ("sygnaly", "file", '=' | '~') => ("s.file", op_sql(f), true),
            ("sygnaly", "powody", '=' | '~') => ("s.powody", op_sql(f), true),
            ("sygnaly", "score" | "match", '=' | '>' | '<') => ("s.score", num_sql(f), false),
            ("sygnaly", "podmiot" | "nazwa", '=' | '~') => ("p.nazwa", op_sql(f), true),
            ("slady", "osoba", '=' | '~') => ("s.osoba", op_sql(f), true),
            ("slady", "domena", '=' | '~') => ("s.domena", op_sql(f), true),
            ("slady", "tytul", '=' | '~') => ("s.tytul", op_sql(f), true),
            ("slady", "url", '=' | '~') => ("s.url", op_sql(f), true),
            ("slady", "snippet", '=' | '~') => ("s.snippet", op_sql(f), true),
            ("slady", "zrodlo", '=' | '~') => ("s.zrodlo", op_sql(f), true),
            _ => return Err(format!("unknown filter {}{} for {}", f.key, f.op, object)),
        };
        if text {
            // fold: wyszukiwanie odporne na wielkość liter i polskie znaki
            let folded = crate::ontology::fold_str(&f.val);
            if f.op == '~' {
                conds.push(format!("fold({col}) LIKE {p}"));
                vals.push(format!("%{}%", folded));
            } else if sql_op == "=" && folded.contains('*') {
                // wildcard: cpv=72* → prefiks LIKE '72%'
                conds.push(format!("fold({col}) LIKE {p}"));
                vals.push(folded.replace('*', "%"));
            } else {
                conds.push(format!("fold({col}) = {p}"));
                vals.push(folded);
            }
        } else {
            conds.push(format!("{col} {sql_op} {p}"));
            vals.push(f.val.clone());
        }
    }
    Ok((conds.join(" AND "), vals))
}

fn op_sql(f: &Filter) -> &'static str {
    if f.op == '~' {
        "LIKE"
    } else {
        "="
    }
}

fn num_sql(f: &Filter) -> &'static str {
    match (f.op, f.inclusive) {
        ('>', true) => ">=",
        ('<', true) => "<=",
        ('>', false) => ">",
        ('<', false) => "<",
        _ => "=",
    }
}

/// Warunek istnienia powiązanego obiektu (pierwszy człon → kolejny).
/// `{W}` podstawiane jest warunkami filtra obiektu potomnego.
fn link_exists(main: &str, term: &str) -> Result<&'static str, String> {
    let s = match (main, term) {
        ("podmioty", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i WHERE i.podmiot_id = p.id AND ({W}))"
        }
        ("podmioty", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d WHERE d.podmiot_id = p.id AND ({W}))"
        }
        ("podmioty", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o WHERE o.podmiot_id = p.id AND ({W}))"
        }
        ("podmioty", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n WHERE n.podmiot_id = p.id AND ({W}))"
        }
        ("podmioty", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s WHERE s.podmiot_id = p.id AND ({W}))"
        }
        ("domeny", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s WHERE s.podmiot_id = d.podmiot_id AND ({W}))"
        }
        ("osoby", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s WHERE s.podmiot_id = o.podmiot_id AND ({W}))"
        }
        ("przetargi", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s JOIN podmiot p ON p.id = s.podmiot_id WHERE p.nazwa = t.org AND ({W}))"
        }
        ("interakcje", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s JOIN podmiot p ON p.id = s.podmiot_id WHERE s.podmiot_id = i.podmiot_id AND ({W}))"
        }
        ("notatki", "sygnaly") => {
            "EXISTS (SELECT 1 FROM sygnal s JOIN podmiot p ON p.id = s.podmiot_id WHERE s.podmiot_id = n.podmiot_id AND ({W}))"
        }
        ("sygnaly", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.id = s.podmiot_id AND ({W}))"
        }
        ("sygnaly", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE d.podmiot_id = s.podmiot_id AND ({W}))"
        }
        ("sygnaly", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o JOIN podmiot p ON p.id = o.podmiot_id WHERE o.podmiot_id = s.podmiot_id AND ({W}))"
        }
        ("sygnaly", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t JOIN podmiot p ON p.nazwa = t.org WHERE p.id = s.podmiot_id AND ({W}))"
        }
        ("sygnaly", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i WHERE i.podmiot_id = s.podmiot_id AND ({W}))"
        }
        ("sygnaly", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n JOIN podmiot p ON p.id = n.podmiot_id WHERE n.podmiot_id = s.podmiot_id AND ({W}))"
        }
        ("domeny", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n WHERE n.podmiot_id = d.podmiot_id AND ({W}))"
        }
        ("osoby", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n WHERE n.podmiot_id = o.podmiot_id AND ({W}))"
        }
        ("przetargi", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n JOIN podmiot p ON p.id = n.podmiot_id WHERE p.nazwa = t.org AND ({W}))"
        }
        ("interakcje", "notatki") => {
            "EXISTS (SELECT 1 FROM notatka n JOIN podmiot p ON p.id = n.podmiot_id WHERE n.podmiot_id = i.podmiot_id AND ({W}))"
        }
        ("notatki", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.id = n.podmiot_id AND ({W}))"
        }
        ("notatki", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE d.podmiot_id = n.podmiot_id AND ({W}))"
        }
        ("notatki", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o JOIN podmiot p ON p.id = o.podmiot_id WHERE o.podmiot_id = n.podmiot_id AND ({W}))"
        }
        ("notatki", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t JOIN podmiot p ON p.nazwa = t.org WHERE p.id = n.podmiot_id AND ({W}))"
        }
        ("notatki", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i WHERE i.podmiot_id = n.podmiot_id AND ({W}))"
        }
        ("domeny", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o WHERE o.podmiot_id = d.podmiot_id AND ({W}))"
        }
        ("przetargi", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o JOIN podmiot p ON p.id = o.podmiot_id WHERE p.nazwa = t.org AND ({W}))"
        }
        ("interakcje", "osoby") => {
            "EXISTS (SELECT 1 FROM osoba o JOIN podmiot p ON p.id = o.podmiot_id WHERE o.podmiot_id = i.podmiot_id AND ({W}))"
        }
        ("osoby", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.id = o.podmiot_id AND ({W}))"
        }
        ("osoby", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE d.podmiot_id = o.podmiot_id AND ({W}))"
        }
        ("osoby", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t JOIN podmiot p ON p.nazwa = t.org WHERE p.id = o.podmiot_id AND ({W}))"
        }
        ("osoby", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i WHERE i.podmiot_id = o.podmiot_id AND ({W}))"
        }
        ("podmioty", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t WHERE t.org = p.nazwa AND ({W}))"
        }
        ("domeny", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.id = d.podmiot_id AND ({W}))"
        }
        ("domeny", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i WHERE i.podmiot_id = d.podmiot_id AND ({W}))"
        }
        ("interakcje", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE d.podmiot_id = i.podmiot_id AND ({W}))"
        }
        ("domeny", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t JOIN podmiot p ON p.nazwa = t.org WHERE p.id = d.podmiot_id AND ({W}))"
        }
        ("przetargi", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.nazwa = t.org AND ({W}))"
        }
        ("przetargi", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE p.nazwa = t.org AND ({W}))"
        }
        ("przetargi", "interakcje") => {
            "EXISTS (SELECT 1 FROM interakcja i JOIN podmiot p ON p.id = i.podmiot_id WHERE p.nazwa = t.org AND ({W}))"
        }
        ("interakcje", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p WHERE p.id = i.podmiot_id AND ({W}))"
        }
        ("interakcje", "przetargi") => {
            "EXISTS (SELECT 1 FROM przetarg t JOIN podmiot p ON p.nazwa = t.org WHERE p.id = i.podmiot_id AND ({W}))"
        }
        ("podmioty", "slady") => {
            "EXISTS (SELECT 1 FROM slad s JOIN domena d ON d.nazwa = s.domena WHERE d.podmiot_id = p.id AND ({W}))"
        }
        ("domeny", "slady") => {
            "EXISTS (SELECT 1 FROM slad s WHERE s.domena = d.nazwa AND ({W}))"
        }
        ("slady", "domeny") => {
            "EXISTS (SELECT 1 FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE d.nazwa = s.domena AND ({W}))"
        }
        ("slady", "podmioty") => {
            "EXISTS (SELECT 1 FROM podmiot p JOIN domena d ON d.podmiot_id = p.id WHERE d.nazwa = s.domena AND ({W}))"
        }
        _ => return Err(format!("unknown object: {term}")),
    };
    Ok(s)
}

/// Wykonaj zapytanie; zwraca wiersze jako stringi gotowe do wydruku.
pub fn run(o: &Ontology, q: &Query) -> Result<Vec<String>, String> {
    let first = q.terms.first().ok_or("no terms")?;
    if first.negated {
        return Err("first term cannot be negated".into());
    }
    let main = first.object.as_str();
    let (w0, mut vals) = where_for(main, &first.filters, 0)?;
    let w = if w0.is_empty() { "1=1".to_string() } else { w0 };
    let mut sql = match main {
        "podmioty" => format!(
            "SELECT p.nazwa, COALESCE(p.sektor,''), COALESCE(p.miasto,''), COALESCE(p.pop,0), \
             COALESCE(p.tier_score,0), COALESCE(p.nip,'') \
             FROM podmiot p WHERE {w}"
        ),
        "domeny" => format!(
            "SELECT d.nazwa, CASE WHEN d.mx THEN 'mx' ELSE 'brak-mx' END, \
             COALESCE(d.dmarc,''), COALESCE(d.spf,'') \
             FROM domena d JOIN podmiot p ON p.id = d.podmiot_id WHERE {w}"
        ),
        "osoby" => format!(
            "SELECT o.email, COALESCE(o.rola,''), COALESCE(o.telefon,''), p.nazwa \
             FROM osoba o JOIN podmiot p ON p.id = o.podmiot_id WHERE {w}"
        ),
        "przetargi" => format!(
            "SELECT t.tytul, COALESCE(t.org,''), COALESCE(t.deadline,''), COALESCE(t.match_score,0), \
             COALESCE(t.cpv,''), COALESCE(t.status,'') \
             FROM przetarg t WHERE {w}"
        ),
        "interakcje" => format!(
            "SELECT i.ts, i.typ, COALESCE(i.email,''), COALESCE(i.temat,''), \
             COALESCE(i.wynik,''), COALESCE(i.ref_id,'') \
             FROM interakcja i WHERE {w}"
        ),
        "notatki" => format!(
            "SELECT n.ts, COALESCE(n.autor,''), COALESCE(p.nazwa,''), n.tresc \
             FROM notatka n JOIN podmiot p ON p.id = n.podmiot_id WHERE {w}"
        ),
        "sygnaly" => format!(
            "SELECT s.ts, COALESCE(s.typ,''), COALESCE(s.kind,''), COALESCE(s.host,''), \
             COALESCE(s.comm,''), COALESCE(s.score,0), COALESCE(s.powody,'') \
             FROM sygnal s LEFT JOIN podmiot p ON p.id = s.podmiot_id WHERE {w}"
        ),
        "slady" => format!(
            "SELECT s.ts, s.osoba, COALESCE(s.tytul,''), COALESCE(s.domena,''), \
             COALESCE(s.snippet,''), s.url \
             FROM slad s WHERE {w}"
        ),
        other => return Err(format!("unknown object: {other}")),
    };

    // Kolejne człony: pozytywny = ma powiązany obiekt, negacja = bez takiego obiektu.
    for term in &q.terms[1..] {
        let (tw0, tv) = where_for(&term.object, &term.filters, vals.len())?;
        let tw = if tw0.is_empty() {
            "1=1".to_string()
        } else {
            tw0
        };
        let cond = if term.object == main {
            format!("({tw})")
        } else {
            link_exists(main, &term.object)?.replace("{W}", &tw)
        };
        if term.negated {
            sql.push_str(&format!(" AND NOT ({cond})"));
        } else {
            sql.push_str(&format!(" AND ({cond})"));
        }
        vals.extend(tv);
    }
    let order = match main {
        "podmioty" => " ORDER BY COALESCE(p.tier_score,0) DESC, p.nazwa",
        "domeny" => " ORDER BY d.nazwa",
        "osoby" => " ORDER BY p.nazwa, o.email",
        "przetargi" => " ORDER BY COALESCE(t.match_score,0) DESC, t.deadline, t.tytul",
        "interakcje" => " ORDER BY i.ts DESC",
        "notatki" => " ORDER BY n.ts DESC",
        "sygnaly" => " ORDER BY s.ts DESC",
        "slady" => " ORDER BY s.ts DESC, s.id DESC",
        _ => "",
    };
    sql.push_str(order);
    sql.push_str(&format!(" LIMIT {}", q.limit));

    let conn = o.conn();
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("SQL: {e}"))?;
    let ncols = stmt.column_count();
    let pv: Vec<&str> = vals.iter().map(|s| s.as_str()).collect();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(pv), move |r| {
            let mut cells = Vec::with_capacity(ncols);
            for i in 0..ncols {
                let v: String = r
                    .get_ref(i)
                    .ok()
                    .map(|vr| match vr {
                        rusqlite::types::ValueRef::Text(t) => {
                            String::from_utf8_lossy(t).to_string()
                        }
                        rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                cells.push(v);
            }
            Ok(cells.join(" | "))
        })
        .map_err(|e| format!("SQL: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .map_err(|e| e.to_string())
}

/// Wyszukiwanie globalne: fraza we wszystkich obiektach ontologii.
/// Zwraca sekcje (nazwa obiektu, wiersze) w stałej kolejności.
pub fn search_all(
    o: &Ontology,
    phrase: &str,
    limit: usize,
) -> Result<Vec<(&'static str, Vec<String>)>, String> {
    let objects = [
        "podmioty",
        "domeny",
        "osoby",
        "przetargi",
        "interakcje",
        "notatki",
        "sygnaly",
        "slady",
    ];
    let mut out = Vec::with_capacity(objects.len());
    for obj in objects {
        let q = Query {
            terms: vec![Term {
                negated: false,
                object: obj.to_string(),
                filters: vec![Filter {
                    key: "szukaj".into(),
                    op: '~',
                    inclusive: false,
                    val: phrase.trim().to_string(),
                }],
            }],
            limit: limit.max(1),
        };
        let rows = run(o, &q)?;
        out.push((obj, rows));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_rozpoznaje_filtry_i_negacje() {
        let q =
            parse("podmioty[sektor=water,pop>100000] !interakcje[email_sent] limit 10").unwrap();
        assert_eq!(q.limit, 10);
        assert_eq!(q.terms.len(), 2);
        assert_eq!(q.terms[0].object, "podmioty");
        assert_eq!(q.terms[0].filters[0].key, "sektor");
        assert_eq!(q.terms[0].filters[1].op, '>');
        assert!(q.terms[1].negated);
        assert_eq!(q.terms[1].object, "interakcje");
    }

    #[test]
    fn parser_lapie_bledy() {
        assert!(parse("").is_err());
        assert!(parse("podmioty[sektor water]").is_err());
        assert!(parse("podmioty[sektor=water").is_err());
        assert!(parse("limit 10").is_err());
    }

    #[test]
    fn run_filtruje_podmioty_po_sektorze() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"ZWiK A","email":"a@a.pl","sector":"wodociagi","pop":500000,"source":"t"},
              {"org":"Gabinet B","email":"b@b.pl","sector":"szpital","pop":1000,"source":"t"}
            ]}"#,
        )
        .unwrap();
        let q = parse("podmioty[sektor=wodociagi] limit 10").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("ZWiK A"));
    }

    #[test]
    fn parser_prefix_myslnika_i_wildcard() {
        let q = parse("podmioty[tier=HOT,pop>=100] -domeny[dmarc=brak] limit 5").unwrap();
        assert!(q.terms[1].negated);
        assert_eq!(q.terms[1].object, "domeny");
        assert!(q.terms[0].filters[1].inclusive);
        assert_eq!(q.terms[0].filters[1].op, '>');
    }

    #[test]
    fn run_domeny_dmarc_brak() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"A","email":"a@a.pl","sector":"wodociagi","source":"t"},
              {"org":"B","email":"b@b.pl","sector":"wodociagi","source":"t"}
            ]}"#,
        )
        .unwrap();
        o.set_domena_mail("a.pl", Some("v=spf1"), Some("v=DMARC1; p=reject"));
        let q = parse("domeny[dmarc=brak] limit 50").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("b.pl"));
    }

    #[test]
    fn run_tier_hot_i_pozytywny_czlon() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"A","email":"a@a.pl","sector":"wodociagi","source":"t"},
              {"org":"B","email":"b@b.pl","sector":"wodociagi","source":"t"}
            ]}"#,
        )
        .unwrap();
        o.conn()
            .execute("UPDATE podmiot SET tier_score = 20 WHERE nazwa = 'A'", [])
            .unwrap();
        let q = parse("podmioty[tier=HOT] domeny[dmarc=brak] limit 50").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("A"));
    }

    #[test]
    fn run_negacja_przetargi_i_since() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"A","email":"a@a.pl","sector":"wodociagi","source":"t"},
              {"org":"B","email":"b@b.pl","sector":"wodociagi","source":"t"}
            ]}"#,
        )
        .unwrap();
        o.upsert_przetarg("Serwer", "A", "u1", "2027-01-01", "72000000", 20)
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let _ = o.log_interakcja(&crate::ontology::NewInterakcja {
            typ: "email_sent".into(),
            kierunek: "out".into(),
            email: "b@b.pl".into(),
            temat: "x".into(),
            ts: now,
            wynik: "-".into(),
            ref_id: "r".into(),
        });
        let q = parse("podmioty[sektor=wodociagi] -przetargi[cpv=72*] limit 50").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("B"));

        let q =
            parse("podmioty[sektor=wodociagi] !interakcje[email_sent,since=30d] limit 50").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("A"));
    }

    #[test]
    fn run_negacja_wylacza_kontaktowanych() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"A","email":"a@a.pl","sector":"wodociagi","source":"t"},
              {"org":"B","email":"b@b.pl","sector":"wodociagi","source":"t"}
            ]}"#,
        )
        .unwrap();
        let _ = o.log_interakcja(&crate::ontology::NewInterakcja {
            typ: "email_sent".into(),
            kierunek: "out".into(),
            email: "a@a.pl".into(),
            temat: "x".into(),
            ts: 0,
            wynik: "-".into(),
            ref_id: "r".into(),
        });
        let q = parse("podmioty[sektor=wodociagi] !interakcje[email_sent] limit 50").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1, "tylko B bez kontaktu");
        assert!(rows[0].contains("B"));
    }

    #[test]
    fn english_first_i_slady_osoby() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"A","email":"a@a.pl","sector":"wodociagi","city":"Krakow","source":"t"},
              {"org":"B","email":"b@b.pl","sector":"szpital","city":"Police","source":"t"}
            ]}"#,
        )
        .unwrap();
        o.conn()
            .execute("UPDATE podmiot SET tier_score = 20 WHERE nazwa = 'A'", [])
            .unwrap();
        // angielskie nazwy obiektów i filtrów
        let q = parse("entities[tier=HOT] domains[dmarc=none] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let q = parse("persons[search=a@a.pl] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let q = parse("tenders[cpv=72*] limit 10").unwrap();
        assert!(run(&o, &q).unwrap().is_empty());
        let q = parse("signals[score>60] limit 10").unwrap();
        assert!(run(&o, &q).unwrap().is_empty());

        // publiczne ślady osoby
        let items = vec![
            crate::ontology::NewSlad {
                osoba: "Jan Kowalski".into(),
                tytul: "Profil publiczny".into(),
                url: "https://example.pl/jan".into(),
                snippet: "Jan Kowalski — publiczny ślad".into(),
                domena: "example.pl".into(),
                zrodlo: "web".into(),
                ref_id: "jan kowalski|https://example.pl/jan".into(),
            },
            crate::ontology::NewSlad {
                osoba: "Jan Kowalski".into(),
                tytul: "Drugi wpis".into(),
                url: "https://other.pl/jk".into(),
                snippet: "inny".into(),
                domena: "other.pl".into(),
                zrodlo: "web".into(),
                ref_id: "jan kowalski|https://other.pl/jk".into(),
            },
        ];
        assert_eq!(o.add_slady(&items).unwrap(), (2, 2));
        let q = parse("traces[person=\"Jan Kowalski\"] limit 10").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.contains("Jan Kowalski")));
        let q = parse("traces[domain=example.pl,search=publiczny] limit 10").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("https://example.pl/jan"));
        let sections = search_all(&o, "publiczny", 10).unwrap();
        let map: std::collections::HashMap<_, _> = sections.into_iter().collect();
        assert_eq!(map["slady"].len(), 1);
        assert!(map["slady"][0].contains("https://example.pl/jan"));
    }

    #[test]
    fn run_folduje_polskie_znaki_i_wielkosc_liter() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"ZWiK Paczków","email":"biuro@zwik.paczkow.pl","sector":"wodociągi","city":"Kraków","source":"t"}
            ]}"#,
        )
        .unwrap();
        let q = parse("podmioty[nazwa~paczkow] limit 10").unwrap();
        assert_eq!(
            run(&o, &q).unwrap().len(),
            1,
            "bez diakrytyku znajduje nazwę"
        );
        let q = parse("podmioty[miasto=krakow] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1, "= też bez diakrytyków");
        let q = parse("podmioty[sektor=WODOCIAGI] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1, "sektor bez diakrytyków");
    }

    #[test]
    fn run_osoby_i_szukaj_globalne() {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"ZWiK Police","email":"przetargi@zwik.police.pl","sector":"wodociagi","city":"Police","source":"t"}
            ]}"#,
        )
        .unwrap();
        let q = parse("osoby[email~przetargi] limit 10").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("przetargi@zwik.police.pl"));
        let q = parse("osoby[szukaj=police] podmioty[sektor=wodociagi] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let q = parse("podmioty[szukaj=zwik.police.pl] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1, "szuka też po domenie/emailu");
        // fraza z odstępem w cudzysłowie
        let q = parse("podmioty[szukaj=\"zwik police\"] limit 10").unwrap();
        let rows = run(&o, &q).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("Police"));
        let sections = search_all(&o, "police", 10).unwrap();
        let map: std::collections::HashMap<_, _> = sections.into_iter().collect();
        assert_eq!(map["podmioty"].len(), 1);
        assert_eq!(map["domeny"].len(), 1);
        assert_eq!(map["osoby"].len(), 1);

        // notatki analityka: dodawanie, filtr, link i wyszukiwanie
        let pid: i64 = o
            .conn()
            .query_row("SELECT id FROM podmiot LIMIT 1", [], |r| r.get(0))
            .unwrap();
        o.add_notatka(pid, "analityk", "Spotkanie w sprawie pilotażu")
            .unwrap();
        let q = parse("notatki[tresc~pilota] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let q = parse("podmioty[szukaj=pilota] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1, "szuka też po notatkach");
        let q = parse("podmioty[szukaj=police] notatki[tresc~pilota] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let sections = search_all(&o, "pilota", 10).unwrap();
        let map: std::collections::HashMap<_, _> = sections.into_iter().collect();
        assert_eq!(map["notatki"].len(), 1);
        assert_eq!(map["podmioty"].len(), 1);

        // sygnały Talusa: import, link po domenie, filtr i wyszukiwanie
        let raw = r#"{"ts":"2026-12-19T14:09:17Z","type":"alert","pid":42,"comm":"encrypt0r","opens":812,"score":85,"early":false,"reasons":["marker"],"domain":"zwik.police.pl"}"#;
        let ev = crate::talus::parse_events(raw, false).unwrap();
        let (r, ins, linked) = o.add_talus_events(&ev).unwrap();
        assert_eq!((r, ins, linked), (1, 1, 1));
        assert_eq!(o.add_talus_events(&ev).unwrap().1, 0, "dedupe po ref_id");
        let q = parse("sygnaly[score>60] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let q = parse("podmioty[szukaj=encrypt0r] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1, "szuka też po sygnałach");
        let q = parse("podmioty[szukaj=police] sygnaly[typ=alert] limit 10").unwrap();
        assert_eq!(run(&o, &q).unwrap().len(), 1);
        let sections = search_all(&o, "encrypt0r", 10).unwrap();
        let map: std::collections::HashMap<_, _> = sections.into_iter().collect();
        assert_eq!(map["sygnaly"].len(), 1);
    }
}
