//! store — trwałość: zapis/odczyt rankingu i audytów (JSON) do katalogu roboczego.
//!
//! MVP: pliki flat (rank.json, audits.json); docelowo SQLite. API zostaje.

use crate::dnsmini::Answer;
use crate::export::{collect, DnsAudit};
use crate::model::Lead;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

/// Pasywny DNS-audit domeny leadu (MX + NS + TXT/SPF + A + DMARC, timeout 2 s).
/// Zero aktywnego skanowania — zapytania równoważne zwykłemu resolverowi.
pub fn audit_domain(domain: &str, server: &str) -> DnsAudit {
    let t = Duration::from_secs(2);
    let mut answers: Vec<(&str, Answer)> = Vec::new();
    for (kind, qtype) in [("MX", 15u16), ("NS", 2), ("TXT", 16), ("A", 1)] {
        if let Ok(ans) = crate::dnsmini::query(domain, qtype, server, t) {
            answers.push((kind, ans));
        }
    }

    // DMARC żyje pod _dmarc.<domain>; trzymamy odpowiedź osobno, żeby awaria
    // jednego z wcześniejszych zapytań nie przesuwała indeksów.
    let dmarc_name = format!("_dmarc.{domain}");
    let dmarc_answer = crate::dnsmini::query(&dmarc_name, 16, server, t).ok();

    let mut audit = collect(domain, &answers);
    if let Some(ans) = dmarc_answer {
        if !ans.is_nxdomain() {
            if let Some(d) = ans
                .txt_strings()
                .into_iter()
                .find(|t| t.to_lowercase().starts_with("v=dmarc1"))
            {
                audit.dmarc = Some(d);
            }
        }
    }
    audit.analyze();
    audit
}

/// Liczba równoległych audytów DNS (1 = tryb sekwencyjny).
fn dns_workers() -> usize {
    std::env::var("SCRYER_DNS_WORKERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(8)
        .clamp(1, 32)
}

/// Audyt całego rankingu. Domeny są deduplikowane i dzielone między wątki,
/// a wynik wraca jako posortowana mapa — kolejność i manifest pozostają
/// deterministyczne niezależnie od liczby workerów.
pub fn audit_all(leads: &[Lead], server: &str) -> BTreeMap<String, DnsAudit> {
    let domains: Vec<String> = leads
        .iter()
        .filter_map(|l| l.effective_domain())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if domains.is_empty() {
        return BTreeMap::new();
    }

    let workers = dns_workers().min(domains.len());
    let chunk_size = domains.len().div_ceil(workers);
    let mut out = BTreeMap::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = domains
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|d| (d.clone(), audit_domain(d, server)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            if let Ok(rows) = handle.join() {
                out.extend(rows);
            }
        }
    });
    out
}

/// Zapis JSON do pliku (pretty).
pub fn write_json(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let s = serde_json::to_string_pretty(value).unwrap_or_else(|_| "[]".into());
    std::fs::write(path, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_all_pusta_lista_nie_dzwoni_do_sieci() {
        let audits = audit_all(&[], "127.0.0.1");
        assert!(audits.is_empty());
    }

    #[test]
    fn write_json_pisze_pretty() {
        let dir = std::env::temp_dir().join(format!("scryer-store-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("t.json");
        let v = serde_json::json!({"a": 1});
        write_json(&p, &v).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("\"a\": 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
