//! bzp — ingest ogłoszeń przetargowych (BZP) i scoring dopasowania do Talusa.
//!
//! Filozofia "own your stack": rdzeń deterministyczny (parsowanie + scoring
//! na zamrożonych fixtures), fetch opcjonalny. Kupujący już mają budżet —
//! to jest kanał sprzedaży z najwyższą konwersją.
//!
//! Format wejścia: JSON array lub {"items":[...]} z tolerowanymi kluczami
//! (title/tytul, org/organizator, url, published, deadline, cpv, city).
//! Scoring: dopasowanie słów kluczowych przedmiotu do portfela Talus
//! (SIEM/SOC/monitoring zdarzeń/eBPF/EDR/detekcja incydentów) + waga sektora.

use serde::{Deserialize, Serialize};

/// Jedno ogłoszenie przetargowe po normalizacji.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct Tender {
    #[serde(default, alias = "tytul", alias = "nazwa")]
    pub title: String,
    #[serde(default, alias = "organizator", alias = "zamawiajacy")]
    pub org: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub published: String,
    #[serde(alias = "termin", default)]
    pub deadline: String,
    /// Kod CPV (wspólny słownik zamówień UE) — 72xxxxx usługi IT.
    #[serde(default)]
    pub cpv: String,
    #[serde(default, alias = "miejscowosc")]
    pub city: String,
    /// NIP zamawiającego (jeśli źródło podaje — BZP podaje organizationNationalId).
    #[serde(default, alias = "organizationNationalId")]
    pub nip: String,
    /// Kod/ nazwa województwa (BZP: organizationProvince, np. PL16).
    #[serde(default)]
    pub province: String,
}

/// Wczytanie wsadu: array albo {"items":[...]}.
pub fn load(raw: &str) -> Result<Vec<Tender>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Wrap {
        #[serde(default = "Vec::new", alias = "ogloszenia")]
        items: Vec<Tender>,
    }
    if let Ok(v) = serde_json::from_str::<Vec<Tender>>(raw) {
        return Ok(v);
    }
    serde_json::from_str::<Wrap>(raw).map(|w| w.items)
}

/// Wynik dopasowania ogłoszenia do oferty Talus.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub score: u32,
    pub reasons: Vec<String>,
}

/// Słowa kluczowe przedmiotu zamówienia → punkty. Audit-ready: każdy punkt ma powód.
const SIGNALS: &[(&str, u32, &str)] = &[
    ("siem", 8, "SIEM w przedmiocie"),
    ("soc", 8, "SOC w przedmiocie"),
    ("monitoring zdarzen", 8, "monitoring zdarzeń bezpieczeństwa"),
    ("monitoring bezpieczen", 8, "monitoring bezpieczeństwa"),
    ("zarzadzanie incident", 8, "zarządzanie incydentami"),
    ("detekcja incydent", 8, "detekcja incydentów"),
    ("edr", 6, "EDR w przedmiocie"),
    ("xdr", 6, "XDR w przedmiocie"),
    ("ids", 5, "IDS/IPS"),
    ("ips", 4, "IPS"),
    ("logi", 3, "logi/zbieranie logów"),
    (" zbieranie log", 3, "zbieranie logów"),
    ("analyz", 3, "analiza zdarzeń"),
    (
        "ibpl",
        4,
        "IBPL/ustawa o krajowym systemie cyberbezpieczeństwa",
    ),
    ("ksc", 4, "KSC w przedmiocie"),
    ("nis2", 4, "NIS2"),
    ("hsm", 2, "HSM (otoczenie bezpieczeństwa)"),
    ("soc ", 8, "SOC"),
];

/// Sektory podwyższone (KSC kluczowe) — w nazwie organizatora.
const SECTORS: &[(&str, u32, &str)] = &[
    ("szpital", 3, "sektor zdrowie"),
    ("medyczn", 3, "sektor zdrowie"),
    ("zdrowotn", 3, "sektor zdrowie"),
    ("opieki zdrowotnej", 3, "sektor zdrowie"),
    ("wodociag", 3, "wod-kan"),
    ("zwik", 3, "wod-kan"),
    ("mpwik", 3, "wod-kan"),
    ("energety", 3, "energetyka"),
    ("dystrybucj", 2, "dystrybucja energii"),
    ("elektrociep", 2, "ciepłownictwo"),
    ("gaz", 2, "gazownictwo"),
    ("kolej", 2, "transport kolejowy"),
    ("lotnisko", 2, "transport lotniczy"),
    ("urzad", 1, "administracja"),
    ("miast", 1, "samorząd"),
    ("gmin", 1, "samorząd"),
    ("bank", 2, "finanse"),
];

/// Kod CPV 72 = usługi IT/software → bonus.
fn cpv_bonus(cpv: &str) -> Option<(u32, String)> {
    let c: String = cpv
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .take(2)
        .collect();
    match c.as_str() {
        "72" => Some((4, "CPV 72xxx: usługi IT".into())),
        "64" => Some((2, "CPV 64xxx: usługi telekomunikacyjne".into())),
        _ => None,
    }
}

// ──────────────────────────────── konektor BZP (e-Zamówienia) ────────────

/// Publiczne API BZP (bez klucza, limit 30 req/min/IP).
pub const BZP_API: &str = "https://ezamowienia.gov.pl/mo-board/api/v1/notice";
const BZP_UA: &str = "Scryer/0.2 (+https://hartwell-labs.pl; contact: contact@hartwell-labs.pl)";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiNotice {
    #[serde(default)]
    order_object: Option<String>,
    #[serde(default)]
    cpv_code: Option<String>,
    #[serde(default)]
    submitting_offers_date: Option<String>,
    #[serde(default)]
    organization_name: Option<String>,
    #[serde(default)]
    organization_city: Option<String>,
    #[serde(default)]
    organization_province: Option<String>,
    #[serde(default)]
    organization_national_id: Option<String>,
    #[serde(default)]
    publication_date: Option<String>,
    #[serde(default)]
    object_id: Option<String>,
}

/// Kod TERYT województwa z API BZP (PL02..PL32) → nazwa w bazie.
pub fn province_name(code: &str) -> String {
    let c = code.trim().to_uppercase();
    match c.as_str() {
        "PL02" => "dolnośląskie",
        "PL04" => "kujawsko-pomorskie",
        "PL06" => "lubelskie",
        "PL08" => "lubuskie",
        "PL10" => "łódzkie",
        "PL12" => "małopolskie",
        "PL14" => "mazowieckie",
        "PL16" => "opolskie",
        "PL18" => "podkarpackie",
        "PL20" => "podlaskie",
        "PL22" => "pomorskie",
        "PL24" => "śląskie",
        "PL26" => "świętokrzyskie",
        "PL28" => "warmińsko-mazurskie",
        "PL30" => "wielkopolskie",
        "PL32" => "zachodniopomorskie",
        _ => code.trim(),
    }
    .to_string()
}

/// Zamień czas ISO ("2026-12-23T09:00:00Z") na datę YYYY-MM-DD.
pub fn date_only(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
        t[..10].to_string()
    } else {
        t.to_string()
    }
}

/// Pierwszy token kodu CPV: "72260000-6 (Usługi...)" → "72260000-6".
fn norm_cpv(raw: &str) -> String {
    raw.split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .to_string()
}

/// UTC YYYY-MM-DD przesunięte o `days` od dziś (bez zależności chrono).
fn utc_date_shift(days: i64) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let z = secs.div_euclid(86400) + days;
    // Howard Hinnant: days from civil (1970-01-01)
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Odpowiedź API → lista Tenderów (czysta funkcja, testowalna bez sieci).
pub fn parse_api_notices(raw: &str) -> Result<Vec<Tender>, String> {
    let list: Vec<ApiNotice> = serde_json::from_str(raw).map_err(|e| format!("BZP JSON: {e}"))?;
    let mut out = Vec::with_capacity(list.len());
    for n in list {
        let oid = n.object_id.unwrap_or_default();
        if oid.is_empty() {
            continue;
        }
        let title = n.order_object.unwrap_or_default().trim().to_string();
        if title.is_empty() {
            continue;
        }
        out.push(Tender {
            title,
            org: n.organization_name.unwrap_or_default().trim().to_string(),
            url: format!("https://ezamowienia.gov.pl/mo-client-board/bzp/notice-details/{oid}"),
            published: date_only(&n.publication_date.unwrap_or_default()),
            deadline: date_only(&n.submitting_offers_date.unwrap_or_default()),
            cpv: norm_cpv(&n.cpv_code.unwrap_or_default()),
            city: n.organization_city.unwrap_or_default(),
            nip: n.organization_national_id.unwrap_or_default(),
            province: province_name(&n.organization_province.unwrap_or_default()),
        });
    }
    Ok(out)
}

fn http_get(url: &str) -> Result<String, String> {
    use std::io::Read as _;
    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(30))
        .set("Accept", "application/json")
        .set("User-Agent", BZP_UA)
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("BZP API HTTP {code}"),
            other => format!("BZP API: {other}"),
        })?;
    let mut buf = String::new();
    resp.into_reader()
        .take(64 * 1024 * 1024)
        .read_to_string(&mut buf)
        .map_err(|e| format!("BZP odczyt: {e}"))?;
    Ok(buf)
}

/// Pobierz ogłoszenia BZP z ostatnich `days` dni (ogłoszenia o zamówieniu).
/// Paginacja SearchAfter (PageSize=100), throttling 2,1 s między stronami
/// (limit API: 30 zapytań/min). Zwraca maksymalnie `max` ogłoszeń.
pub fn fetch_recent(days: u32, max: usize, notice_type: &str) -> Result<Vec<Tender>, String> {
    if max == 0 {
        return Ok(Vec::new());
    }
    let api = std::env::var("SCRYER_BZP_API").unwrap_or_else(|_| BZP_API.to_string());
    let from = utc_date_shift(-(days as i64));
    let to = utc_date_shift(0);
    let page_size = 100usize.min(max);
    let max_pages = max.div_ceil(page_size).max(1);
    let mut out: Vec<Tender> = Vec::new();
    let mut search_after: Option<String> = None;
    for page in 0..max_pages {
        let mut url = format!(
            "{api}?NoticeType={notice_type}&PublicationDateFrom={from}T00:00:00\
             &PublicationDateTo={to}T23:59:59&PageSize={page_size}"
        );
        if let Some(sa) = &search_after {
            url.push_str(&format!("&SearchAfter={sa}"));
        }
        let body = http_get(&url)?;
        let raw: Vec<serde_json::Value> =
            serde_json::from_str(&body).map_err(|e| format!("BZP JSON: {e}"))?;
        let got = raw.len();
        if got == 0 {
            break;
        }
        let mut last_id: Option<String> = None;
        for v in &raw {
            if let Some(id) = v.get("objectId").and_then(|x| x.as_str()) {
                if !id.is_empty() {
                    last_id = Some(id.to_string());
                }
            }
        }
        let page_tenders = parse_api_notices(&serde_json::to_string(&raw).unwrap_or_default())?;
        out.extend(page_tenders);
        if out.len() >= max {
            out.truncate(max);
            break;
        }
        if got < page_size {
            break;
        }
        let Some(id) = last_id else { break };
        if search_after.as_deref() == Some(id.as_str()) {
            break;
        }
        search_after = Some(id);
        if page + 1 < max_pages {
            std::thread::sleep(std::time::Duration::from_millis(2100));
        }
    }
    Ok(out)
}

/// Scoring jednego ogłoszenia: 0..=~30. Progi: >=15 hot, >=8 warm.
pub fn score(t: &Tender) -> Match {
    let mut s = 0u32;
    let mut reasons = Vec::new();
    let hay = format!(
        "{} {} {}",
        t.title,
        t.title.to_lowercase(),
        t.org.to_lowercase()
    )
    .to_lowercase();

    for (kw, pts, why) in SIGNALS {
        if hay.contains(kw) {
            s += pts;
            reasons.push((*why).to_string());
        }
    }
    for (kw, pts, why) in SECTORS {
        let org_low = t.org.to_lowercase();
        if org_low.contains(kw) {
            s += *pts;
            reasons.push((*why).to_string());
        }
    }
    if let Some((pts, why)) = cpv_bonus(&t.cpv) {
        s += pts;
        reasons.push(why);
    }
    Match { score: s, reasons }
}

/// Ranga kampanijna: HOT (odpowiedź priorytetowa), WARM, COLD (ignoruj).
pub fn tier(m: &Match) -> &'static str {
    match m.score {
        15..=u32::MAX => "HOT",
        8..=14 => "WARM",
        _ => "COLD",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_api_bzp_mapuje_pola_i_url() {
        let raw = r#"[{"noticeType":"ContractNotice","orderObject":"Zakup SIEM",
            "cpvCode":"72260000-6 (Usługi informatyczne)",
            "submittingOffersDate":"2026-12-23T09:00:00Z",
            "publicationDate":"2026-12-15T04:10:30Z",
            "organizationName":"ZWiK Szczecin","organizationCity":"Szczecin",
            "organizationProvince":"PL32","organizationNationalId":"8512624854",
            "objectId":"abc-123","htmlBody":"<html>x</html>"}]"#;
        let t = parse_api_notices(raw).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "Zakup SIEM");
        assert_eq!(t[0].org, "ZWiK Szczecin");
        assert_eq!(t[0].cpv, "72260000-6");
        assert_eq!(t[0].deadline, "2026-12-23");
        assert_eq!(t[0].published, "2026-12-15");
        assert_eq!(t[0].province, "zachodniopomorskie");
        assert_eq!(t[0].nip, "8512624854");
        assert!(t[0].url.ends_with("/notice-details/abc-123"));
        let m = score(&t[0]);
        assert!(m.score >= 15, "score={}", m.score);
    }

    #[test]
    fn daty_i_wojewodztwa() {
        assert_eq!(province_name("PL16"), "opolskie");
        assert_eq!(province_name(""), "");
        assert_eq!(date_only("2027-01-15T10:00:00Z"), "2027-01-15");
        assert_eq!(date_only(""), "");
        let today = utc_date_shift(0);
        assert_eq!(today.len(), 10);
        assert!(today.starts_with("20"));
    }

    #[test]
    fn loader_toleruje_array_i_items() {
        let a = load(r#"[{"title":"Dostawa SIEM","org":"ZWiK X"}]"#).unwrap();
        assert_eq!(a.len(), 1);
        let b = load(r#"{"items":[{"tytul":"Dostawa SIEM","organizator":"ZWiK X"}]}"#).unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(a[0].title, b[0].title);
    }

    #[test]
    fn siem_dla_wodkanu_jest_hot() {
        let t = Tender {
            title: "Zakup i wdrozenie systemu SIEM z obsluga monitoringu zdarzen bezpieczenstwa"
                .into(),
            org: "Miejskie Przedsiebiorstwo Wodociagow i Kanalizacji".into(),
            url: "https://bip.example/1".into(),
            published: "2026-09-29".into(),
            deadline: "2026-10-20".into(),
            cpv: "72260000-6".into(),
            city: "X".into(),
            nip: String::new(),
            province: "zachodniopomorskie".into(),
        };
        let m = score(&t);
        assert!(m.score >= 15, "score={} reasons={:?}", m.score, m.reasons);
        assert_eq!(tier(&m), "HOT");
        assert!(m.reasons.iter().any(|r| r.contains("SIEM")));
        assert!(m.reasons.iter().any(|r| r.contains("wod-kan")));
        assert!(m.reasons.iter().any(|r| r.contains("CPV 72")));
    }

    #[test]
    fn remont_parkingow_jest_cold() {
        let t = Tender {
            title: "Remont parkingu przy urzedzie miasta".into(),
            org: "Urzad Miasta".into(),
            url: String::new(),
            published: String::new(),
            deadline: String::new(),
            cpv: "45210000".into(),
            city: String::new(),
            nip: String::new(),
            province: String::new(),
        };
        let m = score(&t);
        assert_eq!(tier(&m), "COLD");
    }

    #[test]
    fn edr_szpital_warm_plus() {
        let t = Tender {
            title: "Dostawa systemu EDR z wdrozeniem i szkoleniem".into(),
            org: "Samodzielny Publiczny Zaklad Opieki Zdrowotnej".into(),
            url: String::new(),
            published: String::new(),
            deadline: String::new(),
            cpv: String::new(),
            city: String::new(),
            nip: String::new(),
            province: String::new(),
        };
        let m = score(&t);
        assert!(m.score >= 8);
        assert_ne!(tier(&m), "COLD");
    }
}
