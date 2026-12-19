//! bip — konektor centralnego rejestru Biuletynu Informacji Publicznej (gov.pl).
//!
//! Źródło: publiczny eksport ZIP aktywnych podmiotów BIP
//! (`aplikacje.gov.pl/app/bip-back/export/subjects/published`, XML `subjects.xml`).
//! Zawiera nazwę, e-mail, telefon, adres, TERYT gminy i URL strony BIP.
//! Scryer klasyfikuje sektor (KSC: zdrowie/woda/energia/transport/admin/edukacja)
//! i zapisuje podmioty, kontakty (osoby) oraz domeny e-mail do ontologii.

use crate::ontology::fold_str;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Serialize;
use std::io::{Cursor, Read};
use std::time::Duration;

pub const BIP_EXPORT_URL: &str = "https://aplikacje.gov.pl/app/bip-back/export/subjects/published";
const UA: &str = "Scryer/0.2 (+https://hartwell-labs.pl; contact: contact@hartwell-labs.pl)";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BipSubject {
    pub id: String,
    pub name: String,
    pub email: String,
    pub phone: String,
    pub url: String,
    pub place: String,
    pub post_name: String,
    pub street: String,
    pub zip: String,
    pub terc: String,
    pub redactor_email: String,
    pub redactor_phone: String,
}

/// Klasyfikacja sektora po nazwie podmiotu (fold: bez polskich znaków).
/// None = podmiot spoza priorytetów KSC (np. szkoła, biblioteka).
pub fn classify_sector(name: &str) -> Option<&'static str> {
    let n = fold_str(name);
    let any = |keys: &[&str]| keys.iter().any(|k| n.contains(k));
    if any(&[
        "szpital",
        "spzoz",
        "klinicz",
        "medyczn",
        "zdrowotn",
        "opieki zdrowotnej",
        "przychodni",
        "uzdrowisk",
        "sanatoryj",
        "krwiodaw",
        "pogotowia",
        "ratownictwa medycznego",
        "centrum zdrowia",
        "nauki i kultury",
    ]) {
        return Some("szpital");
    }
    if any(&[
        "wodociag",
        "wod-kan",
        "zwik",
        "mpwik",
        "kanalizac",
        "gospodarka wodna",
        "wodne",
        "wodociagi",
        "vod",
    ]) {
        return Some("wodociagi");
    }
    if any(&[
        "energety",
        "elektrown",
        "elektrociepl",
        "cieplown",
        "gazown",
        "dystrybucj",
        "elektroenerget",
        "sieci elektro",
        "pgnig",
        "tauron",
        "enea",
        "energa",
    ]) {
        return Some("energy");
    }
    if any(&[
        "kolej",
        "lotnic",
        "port ",
        "portu",
        "morsk",
        "zeglug",
        "transport",
        "pks",
        "mzk",
        "mpk",
        "drog",
    ]) {
        return Some("transport");
    }
    if any(&[
        "szkol",
        "liceum",
        "technikum",
        "przedszkol",
        "uniwersytet",
        "politechnik",
        "akademia",
        "uczelnia",
        "instytut",
        "centrum ksztalcenia",
    ]) {
        return Some("education");
    }
    if any(&[
        "urzad",
        "gmin",
        "miast",
        "starostw",
        "marszalk",
        "wojewodz",
        "ministerstw",
        "sad ",
        "sadu",
        "prokuratur",
        "policj",
        "straz",
        "skarbow",
        "nfz",
        "zus",
        "krus",
        "agencj",
        "powiat",
        "wojewodztw",
    ]) {
        return Some("admin-publiczna");
    }
    None
}

/// Priorytet sektora do kolejności importu (KSC najpierw).
pub fn sector_priority(sector: Option<&str>) -> u8 {
    match sector {
        Some("szpital") | Some("wodociagi") | Some("energy") => 3,
        Some("admin-publiczna") => 2,
        Some("transport") | Some("education") => 1,
        _ => 0,
    }
}

/// Parsuj `subjects.xml` z eksportu BIP (strumieniowo, bez budowania DOM).
pub fn parse_subjects_xml(xml: &str) -> Result<Vec<BipSubject>, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut out: Vec<BipSubject> = Vec::new();
    let mut cur: Option<BipSubject> = None;
    let mut tag = String::new();
    let mut in_commune = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "row" {
                    cur = Some(BipSubject::default());
                } else if name == "communeTercCode" {
                    in_commune = true;
                } else {
                    tag = name;
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(c) = cur.as_mut() {
                    let text = e
                        .unescape()
                        .map_err(|er| format!("XML BIP: {er}"))?
                        .trim()
                        .to_string();
                    if text.is_empty() {
                        continue;
                    }
                    if in_commune && tag == "code" {
                        c.terc = text;
                        continue;
                    }
                    match tag.as_str() {
                        "id" => c.id = text,
                        "name" => c.name = text,
                        "email" => c.email = text,
                        "phone" => c.phone = text,
                        "url" => c.url = text,
                        "place" => c.place = text,
                        "postName" => c.post_name = text,
                        "street" => c.street = text,
                        "zipCode" => c.zip = text,
                        "redactorEmail" => c.redactor_email = text,
                        "redactorPhone" => c.redactor_phone = text,
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "row" {
                    if let Some(c) = cur.take() {
                        if !c.name.is_empty() {
                            out.push(c);
                        }
                    }
                } else if name == "communeTercCode" {
                    in_commune = false;
                } else if tag == name {
                    tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("XML BIP: {e}")),
        }
    }
    Ok(out)
}

/// Wyciągnij XML z ZIP-a eksportu BIP i sparsuj podmioty.
pub fn parse_subjects_zip(bytes: &[u8]) -> Result<Vec<BipSubject>, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("BIP ZIP: {e}"))?;
    let mut xml = String::new();
    let mut found = false;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("BIP ZIP: {e}"))?;
        if f.name().to_lowercase().ends_with(".xml") {
            xml.reserve(f.size() as usize);
            f.read_to_string(&mut xml)
                .map_err(|e| format!("BIP XML odczyt: {e}"))?;
            found = true;
            break;
        }
    }
    if !found {
        return Err("BIP ZIP: brak pliku XML".into());
    }
    parse_subjects_xml(&xml)
}

/// Pobierz eksport BIP z sieci i zwróć podmioty.
pub fn fetch_subjects() -> Result<Vec<BipSubject>, String> {
    let url = std::env::var("SCRYER_BIP_URL").unwrap_or_else(|_| BIP_EXPORT_URL.to_string());
    let resp = ureq::get(&url)
        .timeout(Duration::from_secs(120))
        .set("User-Agent", UA)
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("BIP HTTP {code}"),
            other => format!("BIP: {other}"),
        })?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("BIP odczyt: {e}"))?;
    parse_subjects_zip(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<resultset>
  <row>
    <communeTercCode><code>1433053</code></communeTercCode>
    <email>szpital@szpital.pl</email>
    <id>141326</id>
    <name>Szpital Powiatowy &amp; Przychodnia</name>
    <phone>+48 25 675 11 46</phone>
    <place>Szczecin</place>
    <postName>Szczecin</postName>
    <street>Wojska Polskiego</street>
    <url>https://bip.szpital.pl/</url>
    <zipCode>70-100</zipCode>
    <redactorEmail>red@szpital.pl</redactorEmail>
  </row>
  <row>
    <communeTercCode><code>1465011</code></communeTercCode>
    <email>zwik@gmina.pl</email>
    <id>141327</id>
    <name>Zakład Wodociągów i Kanalizacji</name>
    <place>Police</place>
    <url>https://bip.police.pl/</url>
  </row>
  <row>
    <communeTercCode><code>1465011</code></communeTercCode>
    <id>141328</id>
    <name>Biblioteka Publiczna</name>
  </row>
</resultset>"#;

    #[test]
    fn parser_xml_czyta_pola_i_encje() {
        let s = parse_subjects_xml(XML).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].name, "Szpital Powiatowy & Przychodnia");
        assert_eq!(s[0].terc, "1433053");
        assert_eq!(s[0].place, "Szczecin");
        assert_eq!(s[0].url, "https://bip.szpital.pl/");
        assert_eq!(s[0].redactor_email, "red@szpital.pl");
        assert_eq!(s[1].email, "zwik@gmina.pl");
    }

    #[test]
    fn klasyfikacja_sektorow() {
        assert_eq!(classify_sector("Szpital Powiatowy"), Some("szpital"));
        assert_eq!(
            classify_sector("Zakład Wodociągów i Kanalizacji"),
            Some("wodociagi")
        );
        assert_eq!(
            classify_sector("Elektrownia Cieplna sp. z o.o."),
            Some("energy")
        );
        assert_eq!(
            classify_sector("Urząd Miasta Szczecin"),
            Some("admin-publiczna")
        );
        assert_eq!(classify_sector("Biblioteka Publiczna"), None);
        assert_eq!(sector_priority(Some("szpital")), 3);
        assert_eq!(sector_priority(None), 0);
    }
}
