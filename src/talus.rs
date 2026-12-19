//! talus — integracja z Talus (Hartwell Labs, eBPF EDR dla Linuksa).
//!
//! Wejście: strumień JSON/JSONL z Talusa. Alert ma pola:
//! `ts, pid, uid, comm, opens, score, early, reasons` (score 0–100),
//! zdarzenia procesów: `ts, kind, pid, comm, file`.
//! Scryer przyjmuje alerty (domyślnie), opcjonalnie też zdarzenia,
//! normalizuje je, liczy deterministyczny `ref` (sha256) do deduplikacji
//! i zapisuje jako sygnały w ontologii; linkuje po domenie/hoscie lub nazwie
//! organizacji i podnosi scoring podmiotu (bonus w `backfill_tier_scores`).

use sha2::{Digest, Sha256};

/// Znormalizowany sygnał Talusa (przed zapisem do ontologii).
#[derive(Debug, Clone, PartialEq)]
pub struct TalusEvent {
    pub ts: i64,
    pub typ: String, // alert | event
    pub kind: String,
    pub host: String,
    pub pid: i64,
    pub comm: String,
    pub file: String,
    pub score: i64,
    pub early: bool,
    pub powody: String,
    pub ref_id: String,
    pub org: String,
    pub domain: String,
    pub podmiot_id: Option<i64>,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Czas z Talusa: liczba (unix), ISO 8601, albo sama godzina `HH:MM:SS.mmm`.
fn parse_ts(v: &serde_json::Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return n;
    }
    if let Some(n) = v.as_u64() {
        return n as i64;
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if let Ok(n) = t.parse::<i64>() {
            return n;
        }
        // ISO: YYYY-MM-DDTHH:MM:SS...
        if t.len() >= 19 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
            if let (Ok(y), Ok(m), Ok(d)) = (
                t[0..4].parse::<i64>(),
                t[5..7].parse::<i64>(),
                t[8..10].parse::<i64>(),
            ) {
                let rest = &t[11..];
                let mut it = rest.split(':');
                let hh: i64 = it
                    .next()
                    .and_then(|x| x.get(..2))
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                let mm: i64 = it
                    .next()
                    .and_then(|x| x.get(..2))
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                let ss: i64 = it
                    .next()
                    .and_then(|x| x.get(..2))
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                return days_from_civil(y, m, d) * 86400 + hh * 3600 + mm * 60 + ss;
            }
        }
        // HH:MM:SS(.mmm) — czas dnia Talusa, data = dziś UTC
        if t.len() >= 8 && t.as_bytes()[2] == b':' {
            let hh: i64 = t[0..2].parse().unwrap_or(0);
            let mm: i64 = t[3..5].parse().unwrap_or(0);
            let ss: i64 = t[6..8].parse().unwrap_or(0);
            let today = now_secs().div_euclid(86400);
            return today * 86400 + hh * 3600 + mm * 60 + ss;
        }
    }
    now_secs()
}

fn reasons_str(v: &serde_json::Value) -> String {
    match v.get("reasons").or_else(|| v.get("powody")) {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(" | "),
        Some(serde_json::Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn from_value(v: &serde_json::Value) -> Option<TalusEvent> {
    if !v.is_object() {
        return None;
    }
    let kind = v
        .get("kind")
        .or_else(|| v.get("type"))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let has_score = v.get("score").is_some();
    let has_reasons = v.get("reasons").is_some();
    let is_alert = kind.eq_ignore_ascii_case("alert")
        || v.get("is_alert").and_then(|x| x.as_bool()) == Some(true)
        || (has_score && (has_reasons || v.get("opens").is_some()));
    // nie-alert: wymaga jawnego kind/type zdarzenia (żeby nie łapać śmieci)
    if !is_alert && kind.is_empty() {
        return None;
    }
    let typ = if is_alert { "alert" } else { "event" };
    let canonical = serde_json::to_string(v).unwrap_or_default();
    let ref_id = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    let s = |k: &str| -> String {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let host = {
        let h = s("host");
        if !h.is_empty() {
            h
        } else {
            let h = s("hostname");
            if !h.is_empty() {
                h
            } else {
                s("machine_id")
            }
        }
    };
    let pid = v.get("pid").and_then(|x| x.as_i64()).unwrap_or(0);
    let score = v
        .get("score")
        .and_then(|x| x.as_i64())
        .unwrap_or(0)
        .clamp(0, 100);
    let early = v.get("early").and_then(|x| x.as_bool()).unwrap_or(false);
    Some(TalusEvent {
        ts: parse_ts(
            v.get("ts")
                .or_else(|| v.get("timestamp"))
                .unwrap_or(&v["ts"]),
        ),
        typ: typ.into(),
        kind: if is_alert { "Alert".into() } else { kind },
        host,
        pid,
        comm: if s("comm").is_empty() {
            s("process")
        } else {
            s("comm")
        },
        file: {
            let f = s("file");
            if f.is_empty() {
                s("argv")
            } else {
                f
            }
        },
        score,
        early,
        powody: reasons_str(v),
        ref_id,
        org: if s("org").is_empty() {
            s("organization")
        } else {
            s("org")
        },
        domain: if s("domain").is_empty() {
            s("domena")
        } else {
            s("domain")
        },
        podmiot_id: v.get("podmiot_id").and_then(|x| x.as_i64()),
    })
}

fn collect_values(raw: &str) -> Result<Vec<serde_json::Value>, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    // Najpierw cały dokument JSON (array / obiekt / {"events":[...]}).
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
        let vals = match v {
            serde_json::Value::Array(a) => a,
            serde_json::Value::Object(ref o) => {
                if let Some(serde_json::Value::Array(a)) = o.get("events") {
                    a.clone()
                } else {
                    vec![v]
                }
            }
            _ => Vec::new(),
        };
        return Ok(vals);
    }
    // Fallback: JSONL (jeden obiekt na linię).
    let mut out = Vec::new();
    for (lineno, line) in raw.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(l)
            .map_err(|e| format!("Talus JSONL linia {}: {e}", lineno + 1))?;
        out.push(v);
    }
    Ok(out)
}

/// Parsuj wejście Talusa (JSON lub JSONL). Domyślnie tylko alerty;
/// `include_events` włącza też zdarzenia procesów (kind/type != Alert).
pub fn parse_events(raw: &str, include_events: bool) -> Result<Vec<TalusEvent>, String> {
    let vals = collect_values(raw)?;
    let mut out = Vec::with_capacity(vals.len());
    for v in &vals {
        let Some(ev) = from_value(v) else { continue };
        if ev.typ == "event" && !include_events {
            continue;
        }
        out.push(ev);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_alertu_talusa_i_dedupe_ref() {
        let raw = r#"{"ts":"2026-12-19T14:09:17.100Z","type":"alert","pid":4242,"uid":0,
            "comm":"encrypt0r","opens":812,"score":85,"early":false,
            "reasons":["ransomware-marker extension burst","mass unlink"],
            "host":"mail.zwik.police.pl","domain":"zwik.police.pl"}"#;
        let ev = parse_events(raw, false).unwrap();
        assert_eq!(ev.len(), 1);
        let a = &ev[0];
        assert_eq!(a.typ, "alert");
        assert_eq!(a.kind, "Alert");
        assert_eq!(a.pid, 4242);
        assert_eq!(a.comm, "encrypt0r");
        assert_eq!(a.score, 85);
        assert!(a.powody.contains("ransomware-marker"));
        assert!(a.powody.contains("mass unlink"));
        assert_eq!(a.host, "mail.zwik.police.pl");
        assert_eq!(a.domain, "zwik.police.pl");
        assert_eq!(a.ref_id.len(), 64);
        // ten sam alert drugi raz = ten sam ref
        let ev2 = parse_events(raw, false).unwrap();
        assert_eq!(ev[0].ref_id, ev2[0].ref_id);
        assert!(a.ts > 1_700_000_000);
    }

    #[test]
    fn eventy_domyslnie_pomijane_a_jsonl_dziala() {
        let raw = "{\"ts\":\"14:09:17.100\",\"type\":\"event\",\"kind\":\"Connect\",\"pid\":1234,\"comm\":\"curl\",\"file\":\"93.184.216.34:443\"}\n\
                   {\"ts\":\"14:09:18.000\",\"kind\":\"Alert\",\"pid\":2,\"comm\":\"x\",\"score\":40,\"reasons\":[\"marker\"]}\n";
        let alerts = parse_events(raw, false).unwrap();
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].score, 40);
        let all = parse_events(raw, true).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].typ, "event");
        assert_eq!(all[0].kind, "Connect");
    }
}
