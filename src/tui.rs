//! tui — zaawansowany terminalowy dashboard Scryera (lokalna ontologia SQLite).
//!
//! Zastępuje dawną konsolę HTML: pełny podgląd ontologii bez przeglądarki.
//! Widoki: Pulpit (KPI, tiery, sektory, top leady, zdarzenia), Podmioty,
//! Domeny, Przetargi, Interakcje, Graf (mosty + huby infrastruktury),
//! Zapytanie (język dQuery: `podmioty[tier=HOT] domeny[dmarc=brak] limit 20`).
//!
//! Bez sieci — czyta wyłącznie lokalną bazę `SCRYER_DB` (domyślnie
//! `~/.local/share/scryer/session.db`). Renderowanie jest deterministyczne
//! (Canvas → ANSI), więc da się je testować bez terminala (`--dump`).

use crate::graphx;
use crate::ontology::{fold_str, Ontology};
use crate::query;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, size, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{cursor, execute};
use rusqlite::params;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------------ kolory ---

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

const BG: Rgb = Rgb(9, 13, 20);
const PANEL: Rgb = Rgb(15, 21, 32);
const PANEL2: Rgb = Rgb(21, 29, 44);
const SELECT: Rgb = Rgb(24, 58, 86);
const BORDER: Rgb = Rgb(44, 58, 82);
const TEXT: Rgb = Rgb(216, 224, 238);
const WHITE: Rgb = Rgb(245, 248, 255);
const MUTED: Rgb = Rgb(116, 132, 156);
const DIM: Rgb = Rgb(64, 78, 100);
const ACCENT: Rgb = Rgb(64, 200, 255);
const ACCENT2: Rgb = Rgb(190, 122, 255);
const GREEN: Rgb = Rgb(74, 220, 140);
const AMBER: Rgb = Rgb(255, 196, 80);
const RED: Rgb = Rgb(255, 98, 108);
const HOT: Rgb = Rgb(255, 110, 90);
const WARM: Rgb = Rgb(255, 198, 84);
const COLD: Rgb = Rgb(112, 170, 255);

fn tier_color(tier: &str) -> Rgb {
    match tier {
        "HOT" => HOT,
        "WARM" => WARM,
        _ => COLD,
    }
}

fn tier_of(score: i64) -> &'static str {
    if score >= 15 {
        "HOT"
    } else if score >= 10 {
        "WARM"
    } else {
        "COLD"
    }
}

// ------------------------------------------------------------------ canvas ---

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    fg: Rgb,
    bg: Rgb,
    bold: bool,
}

impl Cell {
    fn blank(bg: Rgb) -> Self {
        Self {
            ch: ' ',
            fg: TEXT,
            bg,
            bold: false,
        }
    }
}

struct Canvas {
    w: usize,
    h: usize,
    cells: Vec<Cell>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        let w = w.max(1);
        let h = h.max(1);
        Self {
            w,
            h,
            cells: vec![Cell::blank(BG); w * h],
        }
    }

    fn set(&mut self, x: i32, y: i32, ch: char, fg: Rgb, bg: Rgb, bold: bool) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let i = y as usize * self.w + x as usize;
        self.cells[i] = Cell { ch, fg, bg, bold };
    }

    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, bg: Rgb) {
        for yy in y..(y + h) {
            for xx in x..(x + w) {
                if xx >= 0 && yy >= 0 && (xx as usize) < self.w && (yy as usize) < self.h {
                    let i = yy as usize * self.w + xx as usize;
                    let old = self.cells[i];
                    self.cells[i] = Cell { bg, ..old };
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_style(&mut self, x: i32, y: i32, w: i32, h: i32, fg: Rgb, bg: Rgb, bold: bool) {
        for yy in y..(y + h) {
            for xx in x..(x + w) {
                self.set(xx, yy, ' ', fg, bg, bold);
            }
        }
    }

    /// Wypisz tekst (jeden znak Unicode = jedna komórka), obcinając do max_w.
    /// Zwraca liczbę zapisanych komórek.
    #[allow(clippy::too_many_arguments)]
    fn put(
        &mut self,
        x: i32,
        y: i32,
        max_w: usize,
        text: &str,
        fg: Rgb,
        bg: Rgb,
        bold: bool,
    ) -> usize {
        let mut n = 0usize;
        for ch in text.chars() {
            if n >= max_w {
                break;
            }
            let ch = if ch.is_control() { ' ' } else { ch };
            self.set(x + n as i32, y, ch, fg, bg, bold);
            n += 1;
        }
        n
    }

    /// Wypisz tekst wyrównany do prawej kończąc na prawej krawędzi `right_x`.
    fn put_right(&mut self, right_x: i32, y: i32, text: &str, fg: Rgb, bg: Rgb, bold: bool) {
        let n = text.chars().count() as i32;
        self.put(right_x - n, y, n.max(0) as usize, text, fg, bg, bold);
    }

    /// Panel z ramką i opcjonalnym tytułem. Wypełnia tło wewnątrz kolorem PANEL.
    fn panel(&mut self, x: i32, y: i32, w: i32, h: i32, title: &str, accent: Rgb) {
        if w < 2 || h < 2 {
            return;
        }
        self.fill(x, y, w, h, PANEL);
        for i in 0..w {
            self.set(x + i, y, '─', BORDER, PANEL, false);
            self.set(x + i, y + h - 1, '─', BORDER, PANEL, false);
        }
        for j in 0..h {
            self.set(x, y + j, '│', BORDER, PANEL, false);
            self.set(x + w - 1, y + j, '│', BORDER, PANEL, false);
        }
        self.set(x, y, '╭', accent, PANEL, false);
        self.set(x + w - 1, y, '╮', accent, PANEL, false);
        self.set(x, y + h - 1, '╰', accent, PANEL, false);
        self.set(x + w - 1, y + h - 1, '╯', accent, PANEL, false);
        if !title.is_empty() {
            let t = format!(" {title} ");
            self.put(x + 2, y, (w - 4).max(0) as usize, &t, accent, PANEL, true);
        }
    }

    fn to_plain(&self) -> String {
        let mut out = String::new();
        for y in 0..self.h {
            let row: String = (0..self.w).map(|x| self.cells[y * self.w + x].ch).collect();
            out.push_str(row.trim_end());
            if y + 1 < self.h {
                out.push('\n');
            }
        }
        out
    }

    fn to_ansi(&self) -> String {
        let mut out = String::with_capacity(self.w * self.h * 10);
        out.push_str("\x1b[?2026h");
        let mut cur: Option<(Rgb, Rgb, bool)> = None;
        for y in 0..self.h {
            out.push_str(&format!("\x1b[{};1H", y + 1));
            for x in 0..self.w {
                let c = self.cells[y * self.w + x];
                let style = (c.fg, c.bg, c.bold);
                if cur != Some(style) {
                    out.push_str("\x1b[0");
                    if c.bold {
                        out.push_str(";1");
                    }
                    out.push_str(&format!(
                        ";38;2;{};{};{};48;2;{};{};{}m",
                        c.fg.0, c.fg.1, c.fg.2, c.bg.0, c.bg.1, c.bg.2
                    ));
                    cur = Some(style);
                }
                out.push(c.ch);
            }
        }
        out.push_str("\x1b[0m\x1b[?2026l");
        out
    }
}

// -------------------------------------------------------------------- dane ---

#[derive(Clone, Default)]
pub struct PodmiotRow {
    pub id: i64,
    pub nazwa: String,
    pub nip: String,
    pub sektor: String,
    pub wojewodztwo: String,
    pub miasto: String,
    pub pop: i64,
    pub ksc: String,
    pub score: i64,
    pub opis: String,
    pub domeny_n: i64,
    pub osoby_n: i64,
    pub maile: i64,
    pub last_ts: i64,
    pub domeny: String,
    pub emaile: String,
}

impl PodmiotRow {
    pub fn tier(&self) -> &'static str {
        tier_of(self.score)
    }
}

#[derive(Clone, Default)]
pub struct DomenaRow {
    pub id: i64,
    pub nazwa: String,
    pub podmiot: String,
    pub podmiot_id: i64,
    pub mx: bool,
    pub spf: String,
    pub dmarc: String,
    pub provider: String,
    pub audyt_ts: i64,
}

impl DomenaRow {
    pub fn brak_dmarc(&self) -> bool {
        self.mx && self.dmarc.trim().is_empty()
    }
    pub fn brak_spf(&self) -> bool {
        self.mx && self.spf.trim().is_empty()
    }
}

#[derive(Clone, Default)]
pub struct PrzetargRow {
    pub id: i64,
    pub tytul: String,
    pub org: String,
    pub url: String,
    pub deadline: String,
    pub cpv: String,
    pub score: i64,
    pub status: String,
    pub created_ts: i64,
}

#[derive(Clone, Default)]
pub struct InterRow {
    pub id: i64,
    pub ts: i64,
    pub typ: String,
    pub kierunek: String,
    pub email: String,
    pub podmiot: String,
    pub temat: String,
    pub wynik: String,
    pub ref_id: String,
}

#[derive(Clone, Default)]
pub struct EventRow {
    pub ts: i64,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Default)]
pub struct HubRow {
    pub typ: String,
    pub wartosc: String,
    pub domeny_n: i64,
    pub podmioty_n: i64,
    pub nazwy: String,
}

#[derive(Clone, Default)]
pub struct Counts {
    pub podmioty: i64,
    pub domeny: i64,
    pub osoby: i64,
    pub przetargi: i64,
    pub interakcje: i64,
    pub audyt: i64,
    pub hot: i64,
    pub warm: i64,
    pub cold: i64,
    pub bez_dmarc: i64,
    pub bez_spf: i64,
    pub domeny_mx: i64,
    pub maile_sent: i64,
    pub contacted: i64,
    pub odpowiedzi: i64,
}

#[derive(Clone, Default)]
pub struct GraphData {
    pub nodes: usize,
    pub edges: usize,
    pub components: usize,
    pub largest: usize,
    pub bridges: Vec<String>,
    pub hubs: Vec<HubRow>,
}

#[derive(Clone, Default)]
pub struct Data {
    pub counts: Counts,
    pub sectors: Vec<(String, i64)>,
    pub podmioty: Vec<PodmiotRow>,
    pub domeny: Vec<DomenaRow>,
    pub przetargi: Vec<PrzetargRow>,
    pub interakcje: Vec<InterRow>,
    pub events: Vec<EventRow>,
    pub attack: Vec<(String, String)>,
    pub graph: GraphData,
    pub load_ms: u128,
}

fn qs(r: &rusqlite::Row, i: usize) -> String {
    r.get::<_, Option<String>>(i)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn qi(r: &rusqlite::Row, i: usize) -> i64 {
    r.get::<_, Option<i64>>(i).ok().flatten().unwrap_or(0)
}

impl Data {
    pub fn load(o: &Ontology, with_graph: bool) -> Result<Self, String> {
        let t0 = Instant::now();
        let c = o.conn();
        let mut d = Data::default();

        let counts = c
            .query_row(
                "SELECT
                   (SELECT COUNT(*) FROM podmiot),
                   (SELECT COUNT(*) FROM domena),
                   (SELECT COUNT(*) FROM osoba),
                   (SELECT COUNT(*) FROM przetarg),
                   (SELECT COUNT(*) FROM interakcja),
                   (SELECT COUNT(*) FROM audyt),
                   (SELECT COUNT(*) FROM podmiot WHERE tier_score >= 15),
                   (SELECT COUNT(*) FROM podmiot WHERE tier_score >= 10 AND tier_score < 15),
                   (SELECT COUNT(*) FROM podmiot WHERE tier_score < 10),
                   (SELECT COUNT(*) FROM domena WHERE mx=1 AND (dmarc IS NULL OR dmarc='')),
                   (SELECT COUNT(*) FROM domena WHERE mx=1 AND (spf IS NULL OR spf='')),
                   (SELECT COUNT(*) FROM domena WHERE mx=1),
                   (SELECT COUNT(*) FROM interakcja WHERE typ='email_sent'),
                   (SELECT COUNT(DISTINCT podmiot_id) FROM interakcja WHERE typ='email_sent' AND podmiot_id IS NOT NULL),
                   (SELECT COUNT(*) FROM interakcja WHERE wynik IN ('odpowiedziano','pilot','optout'))",
                [],
                |r| {
                    Ok(Counts {
                        podmioty: qi(r, 0),
                        domeny: qi(r, 1),
                        osoby: qi(r, 2),
                        przetargi: qi(r, 3),
                        interakcje: qi(r, 4),
                        audyt: qi(r, 5),
                        hot: qi(r, 6),
                        warm: qi(r, 7),
                        cold: qi(r, 8),
                        bez_dmarc: qi(r, 9),
                        bez_spf: qi(r, 10),
                        domeny_mx: qi(r, 11),
                        maile_sent: qi(r, 12),
                        contacted: qi(r, 13),
                        odpowiedzi: qi(r, 14),
                    })
                },
            )
            .map_err(|e| format!("stats: {e}"))?;
        d.counts = counts;

        let mut st = c
            .prepare(
                "SELECT COALESCE(NULLIF(sektor,''),'—'), COUNT(*) FROM podmiot
                 GROUP BY 1 ORDER BY COUNT(*) DESC, 1 LIMIT 8",
            )
            .map_err(|e| e.to_string())?;
        d.sectors = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let mut st = c
            .prepare(
                "SELECT p.id, p.nazwa, COALESCE(p.nip,''), COALESCE(p.sektor,''),
                        COALESCE(p.wojewodztwo,''), COALESCE(p.miasto,''), COALESCE(p.pop,0),
                        COALESCE(p.ksc_status,''), COALESCE(p.tier_score,0), COALESCE(p.opis,''),
                        (SELECT COUNT(*) FROM domena d WHERE d.podmiot_id=p.id),
                        (SELECT COUNT(*) FROM osoba o WHERE o.podmiot_id=p.id),
                        (SELECT COUNT(*) FROM interakcja i WHERE i.podmiot_id=p.id AND i.typ='email_sent'),
                        COALESCE((SELECT MAX(i.ts) FROM interakcja i WHERE i.podmiot_id=p.id), 0),
                        COALESCE((SELECT GROUP_CONCAT(d.nazwa, ', ') FROM domena d WHERE d.podmiot_id=p.id), ''),
                        COALESCE((SELECT GROUP_CONCAT(o.email, ', ') FROM osoba o WHERE o.podmiot_id=p.id), '')
                 FROM podmiot p
                 ORDER BY p.tier_score DESC, p.pop DESC, p.nazwa
                 LIMIT 10000",
            )
            .map_err(|e| e.to_string())?;
        d.podmioty = st
            .query_map([], |r| {
                Ok(PodmiotRow {
                    id: qi(r, 0),
                    nazwa: qs(r, 1),
                    nip: qs(r, 2),
                    sektor: qs(r, 3),
                    wojewodztwo: qs(r, 4),
                    miasto: qs(r, 5),
                    pop: qi(r, 6),
                    ksc: qs(r, 7),
                    score: qi(r, 8),
                    opis: qs(r, 9),
                    domeny_n: qi(r, 10),
                    osoby_n: qi(r, 11),
                    maile: qi(r, 12),
                    last_ts: qi(r, 13),
                    domeny: qs(r, 14),
                    emaile: qs(r, 15),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let mut st = c
            .prepare(
                "SELECT d.id, d.nazwa, COALESCE(p.nazwa,''), COALESCE(d.podmiot_id,0),
                        COALESCE(d.mx,0), COALESCE(d.spf,''), COALESCE(d.dmarc,''),
                        COALESCE(d.mx_provider,''), COALESCE(d.audyt_ts,0),
                        COALESCE(p.tier_score,0)
                 FROM domena d LEFT JOIN podmiot p ON p.id = d.podmiot_id
                 ORDER BY (CASE WHEN d.mx=1 AND (d.dmarc IS NULL OR d.dmarc='') THEN 0 ELSE 1 END),
                          COALESCE(p.tier_score,0) DESC, d.nazwa
                 LIMIT 10000",
            )
            .map_err(|e| e.to_string())?;
        d.domeny = st
            .query_map([], |r| {
                Ok(DomenaRow {
                    id: qi(r, 0),
                    nazwa: qs(r, 1),
                    podmiot: qs(r, 2),
                    podmiot_id: qi(r, 3),
                    mx: qi(r, 4) != 0,
                    spf: qs(r, 5),
                    dmarc: qs(r, 6),
                    provider: qs(r, 7),
                    audyt_ts: qi(r, 8),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let mut st = c
            .prepare(
                "SELECT id, tytul, COALESCE(org,''), COALESCE(url,''), COALESCE(deadline,''),
                        COALESCE(cpv,''), COALESCE(match_score,0), COALESCE(status,'nowy'),
                        COALESCE(created_ts,0)
                 FROM przetarg ORDER BY match_score DESC, deadline ASC, tytul LIMIT 5000",
            )
            .map_err(|e| e.to_string())?;
        d.przetargi = st
            .query_map([], |r| {
                Ok(PrzetargRow {
                    id: qi(r, 0),
                    tytul: qs(r, 1),
                    org: qs(r, 2),
                    url: qs(r, 3),
                    deadline: qs(r, 4),
                    cpv: qs(r, 5),
                    score: qi(r, 6),
                    status: qs(r, 7),
                    created_ts: qi(r, 8),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let mut st = c
            .prepare(
                "SELECT i.id, i.ts, COALESCE(i.typ,''), COALESCE(i.kierunek,''),
                        COALESCE(i.email,''), COALESCE(p.nazwa,''), COALESCE(i.temat,''),
                        COALESCE(i.wynik,'-'), COALESCE(i.ref_id,'')
                 FROM interakcja i LEFT JOIN podmiot p ON p.id = i.podmiot_id
                 ORDER BY i.ts DESC, i.id DESC LIMIT 1000",
            )
            .map_err(|e| e.to_string())?;
        d.interakcje = st
            .query_map([], |r| {
                Ok(InterRow {
                    id: qi(r, 0),
                    ts: qi(r, 1),
                    typ: qs(r, 2),
                    kierunek: qs(r, 3),
                    email: qs(r, 4),
                    podmiot: qs(r, 5),
                    temat: qs(r, 6),
                    wynik: qs(r, 7),
                    ref_id: qs(r, 8),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        // osi czasu: interakcje + audyt (jeden strumień, najnowsze pierwsze)
        let mut events: Vec<EventRow> = d
            .interakcje
            .iter()
            .take(80)
            .map(|i| EventRow {
                ts: i.ts,
                kind: if i.typ == "email_sent" {
                    "MAIL".into()
                } else if i.wynik == "odpowiedziano" {
                    "ODP".into()
                } else {
                    "INT".into()
                },
                text: if i.podmiot.is_empty() {
                    format!("{} — {}", i.email, i.temat)
                } else {
                    format!("{} — {}", i.podmiot, i.temat)
                },
            })
            .collect();
        if let Ok(mut st) = c.prepare(
            "SELECT ts, aktor, akcja, COALESCE(szczegoly,'') FROM audyt
             ORDER BY ts DESC, id DESC LIMIT 40",
        ) {
            if let Ok(rows) = st.query_map([], |r| {
                Ok(EventRow {
                    ts: qi(r, 0),
                    kind: "AUD".into(),
                    text: format!("{} · {} {}", qs(r, 1), qs(r, 2), qs(r, 3)),
                })
            }) {
                events.extend(rows.filter_map(|r| r.ok()));
            }
        }
        events.sort_by_key(|e| std::cmp::Reverse(e.ts));
        events.truncate(60);
        d.events = events;

        d.attack = o.hot_bez_dmarc().unwrap_or_default();

        if with_graph {
            d.graph = load_graph(o, &d);
        }

        d.load_ms = t0.elapsed().as_millis();
        Ok(d)
    }
}

fn load_graph(o: &Ontology, d: &Data) -> GraphData {
    let c = o.conn();
    let Ok(g) = graphx::link_graph(c) else {
        return GraphData::default();
    };
    let comps = g.components();
    let largest = comps.iter().map(|x| x.len()).max().unwrap_or(0);
    let mut plabels: BTreeMap<i64, String> = BTreeMap::new();
    for p in &d.podmioty {
        plabels.insert(p.id, p.nazwa.clone());
    }
    let mut dlabels: BTreeMap<i64, String> = BTreeMap::new();
    let mut dpmap: BTreeMap<i64, i64> = BTreeMap::new();
    for dom in &d.domeny {
        dlabels.insert(dom.id, dom.nazwa.clone());
        dpmap.insert(dom.id, dom.podmiot_id);
    }
    let mut olabels: BTreeMap<i64, String> = BTreeMap::new();
    if let Ok(mut st) = c.prepare("SELECT id, email FROM osoba") {
        if let Ok(rows) = st.query_map([], |r| Ok((qi(r, 0), qs(r, 1)))) {
            for (id, email) in rows.filter_map(|r| r.ok()) {
                olabels.insert(id, email);
            }
        }
    }
    let label = |id: &str| -> String {
        if let Some(rest) = id.strip_prefix("p:") {
            if let Ok(n) = rest.parse::<i64>() {
                return plabels.get(&n).cloned().unwrap_or_else(|| id.to_string());
            }
        } else if let Some(rest) = id.strip_prefix("d:") {
            if let Ok(n) = rest.parse::<i64>() {
                return dlabels.get(&n).cloned().unwrap_or_else(|| id.to_string());
            }
        } else if let Some(rest) = id.strip_prefix("o:") {
            if let Ok(n) = rest.parse::<i64>() {
                return olabels.get(&n).cloned().unwrap_or_else(|| id.to_string());
            }
        } else if let Some(rest) = id.strip_prefix("i:") {
            if let Some((typ, val)) = rest.split_once(':') {
                return format!("{typ} {val}");
            }
        }
        id.to_string()
    };
    let bridges: Vec<String> = g
        .bridges()
        .into_iter()
        .take(24)
        .map(|(a, b)| format!("{} ↔ {}", label(&a), label(&b)))
        .collect();

    let mut hubs: Vec<HubRow> = Vec::new();
    if let Ok(hs) = graphx::infra_hubs(c) {
        for (typ, wartosc, dom_ids) in hs {
            let mut pods: Vec<i64> = dom_ids
                .iter()
                .filter_map(|d| dpmap.get(d).copied())
                .filter(|p| *p > 0)
                .collect();
            pods.sort_unstable();
            pods.dedup();
            let mut names: Vec<String> = pods
                .iter()
                .take(3)
                .map(|p| plabels.get(p).cloned().unwrap_or_else(|| format!("p:{p}")))
                .collect();
            if pods.len() > 3 {
                names.push(format!("+{}", pods.len() - 3));
            }
            hubs.push(HubRow {
                typ,
                wartosc,
                domeny_n: dom_ids.len() as i64,
                podmioty_n: pods.len() as i64,
                nazwy: names.join(", "),
            });
        }
        hubs.sort_by(|a, b| {
            b.podmioty_n
                .cmp(&a.podmioty_n)
                .then_with(|| a.typ.cmp(&b.typ))
                .then_with(|| a.wartosc.cmp(&b.wartosc))
        });
        hubs.truncate(24);
    }

    GraphData {
        nodes: g.nodes.len(),
        edges: g.edges.len(),
        components: comps.len(),
        largest,
        bridges,
        hubs,
    }
}

// -------------------------------------------------------------- formatowanie ---

fn fmt_num(n: i64) -> String {
    let neg = n < 0;
    let s = n.abs().to_string();
    let mut out = String::new();
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(*b as char);
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_ts(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    let days = ts.div_euclid(86400);
    let rem = ts.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn fmt_ago(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    let diff = (now_secs() - ts).max(0);
    if diff < 60 {
        format!("{diff}s temu")
    } else if diff < 3600 {
        format!("{}m temu", diff / 60)
    } else if diff < 86400 {
        format!("{}h temu", diff / 3600)
    } else {
        format!("{}d temu", diff / 86400)
    }
}

fn clock_now() -> String {
    let s = now_secs().rem_euclid(86400);
    format!("{:02}:{:02}:{:02} UTC", s / 3600, (s % 3600) / 60, s % 60)
}

// ------------------------------------------------------------- widoki/stan ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Pulpit,
    Podmioty,
    Domeny,
    Przetargi,
    Interakcje,
    Graf,
    Zapytanie,
}

impl View {
    const ALL: [View; 7] = [
        View::Pulpit,
        View::Podmioty,
        View::Domeny,
        View::Przetargi,
        View::Interakcje,
        View::Graf,
        View::Zapytanie,
    ];
    fn idx(self) -> usize {
        match self {
            View::Pulpit => 0,
            View::Podmioty => 1,
            View::Domeny => 2,
            View::Przetargi => 3,
            View::Interakcje => 4,
            View::Graf => 5,
            View::Zapytanie => 6,
        }
    }
    fn title(self) -> &'static str {
        match self {
            View::Pulpit => "Pulpit",
            View::Podmioty => "Podmioty",
            View::Domeny => "Domeny",
            View::Przetargi => "Przetargi",
            View::Interakcje => "Interakcje",
            View::Graf => "Graf",
            View::Zapytanie => "Zapytanie",
        }
    }
    fn next(self, dir: i32) -> View {
        let n = View::ALL.len() as i32;
        let i = (self.idx() as i32 + dir).rem_euclid(n) as usize;
        View::ALL[i]
    }
    fn from_name(s: &str) -> Option<View> {
        match s.trim().to_lowercase().as_str() {
            "pulpit" | "dashboard" => Some(View::Pulpit),
            "podmioty" => Some(View::Podmioty),
            "domeny" => Some(View::Domeny),
            "przetargi" => Some(View::Przetargi),
            "interakcje" => Some(View::Interakcje),
            "graf" | "graph" => Some(View::Graf),
            "zapytanie" | "query" | "ask" => Some(View::Zapytanie),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct Line {
    text: String,
    fg: Rgb,
    bold: bool,
}

fn ln(text: impl Into<String>, fg: Rgb, bold: bool) -> Line {
    Line {
        text: text.into(),
        fg,
        bold,
    }
}

fn wrap_lines(lines: &[Line], width: usize) -> Vec<Line> {
    let w = width.max(1);
    let mut out: Vec<Line> = Vec::new();
    for l in lines {
        if l.text.is_empty() {
            out.push(Line {
                text: String::new(),
                fg: l.fg,
                bold: l.bold,
            });
            continue;
        }
        let indent: String = l.text.chars().take_while(|c| *c == ' ').collect();
        let indent_n = indent.chars().count();
        let mut cur = indent.clone();
        let mut has_word = false;
        for word in l.text.trim_start_matches(' ').split_whitespace() {
            let mut rest = word;
            loop {
                if rest.is_empty() {
                    break;
                }
                let cur_len = cur.chars().count();
                let rest_len = rest.chars().count();
                if !has_word {
                    if cur_len + rest_len <= w {
                        cur.push_str(rest);
                        has_word = true;
                        break;
                    }
                    let room = w.saturating_sub(cur_len).max(1);
                    let head: String = rest.chars().take(room).collect();
                    cur.push_str(&head);
                    out.push(Line {
                        text: std::mem::take(&mut cur),
                        fg: l.fg,
                        bold: l.bold,
                    });
                    cur = if indent_n < w {
                        indent.clone()
                    } else {
                        String::new()
                    };
                    rest = &rest[head.len()..];
                } else if cur_len + 1 + rest_len <= w {
                    cur.push(' ');
                    cur.push_str(rest);
                    break;
                } else {
                    out.push(Line {
                        text: std::mem::take(&mut cur),
                        fg: l.fg,
                        bold: l.bold,
                    });
                    cur = if indent_n < w {
                        indent.clone()
                    } else {
                        String::new()
                    };
                    has_word = false;
                }
            }
        }
        if has_word || cur.chars().count() > indent_n {
            out.push(Line {
                text: cur,
                fg: l.fg,
                bold: l.bold,
            });
        }
    }
    out
}

struct Modal {
    title: String,
    lines: Vec<Line>,
    scroll: usize,
}

struct App {
    db_label: String,
    data: Data,
    view: View,
    sel: [usize; 7],
    off: [usize; 7],
    list_h: usize,
    search: String,
    search_active: bool,
    tier_filter: u8,
    dom_filter: u8,
    inter_filter: u8,
    sort: u8,
    prz_sort: u8,
    modal: Option<Modal>,
    query_input: String,
    query_result: Vec<String>,
    query_error: Option<String>,
    query_hist: Vec<String>,
    query_hist_pos: Option<usize>,
    query_scroll: usize,
    status: String,
    status_kind: u8,
    quit: bool,
    clock: String,
}

impl App {
    fn new(o: &Ontology, db: &Path) -> Result<Self, String> {
        let data = Data::load(o, true)?;
        let mut app = Self {
            db_label: db.display().to_string(),
            data,
            view: View::Pulpit,
            sel: [0; 7],
            off: [0; 7],
            list_h: 10,
            search: String::new(),
            search_active: false,
            tier_filter: 0,
            dom_filter: 0,
            inter_filter: 0,
            sort: 0,
            prz_sort: 0,
            modal: None,
            query_input: String::new(),
            query_result: Vec::new(),
            query_error: None,
            query_hist: Vec::new(),
            query_hist_pos: None,
            query_scroll: 0,
            status: String::new(),
            status_kind: 0,
            quit: false,
            clock: clock_now(),
        };
        app.set_status_loaded();
        Ok(app)
    }

    fn set_status_loaded(&mut self) {
        let d = &self.data;
        self.status = format!(
            "Załadowano: {} podmiotów · {} domen · {} przetargów · {} interakcji ({} ms)",
            fmt_num(d.counts.podmioty),
            fmt_num(d.counts.domeny),
            fmt_num(d.counts.przetargi),
            fmt_num(d.counts.interakcje),
            d.load_ms
        );
        self.status_kind = 1;
    }

    fn reload(&mut self, o: &Ontology) {
        match Data::load(o, true) {
            Ok(d) => {
                self.data = d;
                self.clamp_all();
                self.set_status_loaded();
            }
            Err(e) => {
                self.status = format!("Błąd odświeżania: {e}");
                self.status_kind = 2;
            }
        }
    }

    fn switch_view(&mut self, v: View) {
        self.view = v;
        self.search_active = false;
        self.modal = None;
    }

    fn reset_sel(&mut self) {
        let vi = self.view.idx();
        self.sel[vi] = 0;
        self.off[vi] = 0;
    }

    fn clamp_all(&mut self) {
        let lp = self.podmioty_idx().len();
        let ld = self.domeny_idx().len();
        let lpr = self.przetargi_idx().len();
        let li = self.interakcje_idx().len();
        let lens = [0usize, lp, ld, lpr, li, 0, 0];
        for (i, &len) in lens.iter().enumerate() {
            if len > 0 {
                self.sel[i] = self.sel[i].min(len - 1);
            } else {
                self.sel[i] = 0;
                self.off[i] = 0;
            }
        }
    }

    // ------------------------------------------------------ listy i filtry ---

    fn podmioty_idx(&self) -> Vec<usize> {
        let needle = fold_str(self.search.trim());
        let mut idx: Vec<usize> = self
            .data
            .podmioty
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                let tier_ok = match self.tier_filter {
                    1 => p.tier() == "HOT",
                    2 => p.tier() == "WARM",
                    3 => p.tier() == "COLD",
                    _ => true,
                };
                if !tier_ok {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                let hay = fold_str(&format!(
                    "{} {} {} {} {} {}",
                    p.nazwa, p.miasto, p.nip, p.sektor, p.domeny, p.emaile
                ));
                hay.contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        match self.sort {
            1 => idx.sort_by(|a, b| {
                let (x, y) = (&self.data.podmioty[*a], &self.data.podmioty[*b]);
                y.pop.cmp(&x.pop).then(y.score.cmp(&x.score))
            }),
            2 => idx.sort_by(|a, b| {
                self.data.podmioty[*a]
                    .nazwa
                    .cmp(&self.data.podmioty[*b].nazwa)
            }),
            3 => idx.sort_by(|a, b| {
                let (x, y) = (&self.data.podmioty[*a], &self.data.podmioty[*b]);
                y.maile
                    .cmp(&x.maile)
                    .then(y.score.cmp(&x.score))
                    .then(y.pop.cmp(&x.pop))
            }),
            _ => {}
        }
        idx
    }

    fn domeny_idx(&self) -> Vec<usize> {
        let needle = fold_str(self.search.trim());
        self.data
            .domeny
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                let f_ok = match self.dom_filter {
                    1 => d.brak_dmarc(),
                    2 => d.brak_spf(),
                    3 => !d.mx,
                    _ => true,
                };
                if !f_ok {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                fold_str(&format!(
                    "{} {} {} {}",
                    d.nazwa, d.podmiot, d.provider, d.spf
                ))
                .contains(&needle)
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn przetargi_idx(&self) -> Vec<usize> {
        let needle = fold_str(self.search.trim());
        let mut idx: Vec<usize> = self
            .data
            .przetargi
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                needle.is_empty()
                    || fold_str(&format!("{} {} {} {}", t.tytul, t.org, t.cpv, t.status))
                        .contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        if self.prz_sort == 1 {
            idx.sort_by(|a, b| {
                let (x, y) = (&self.data.przetargi[*a], &self.data.przetargi[*b]);
                x.deadline.cmp(&y.deadline).then(y.score.cmp(&x.score))
            });
        }
        idx
    }

    fn interakcje_idx(&self) -> Vec<usize> {
        let needle = fold_str(self.search.trim());
        let typy = ["", "email_sent", "email_recv", "notatka"];
        let ftyp = typy[(self.inter_filter as usize).min(typy.len() - 1)];
        self.data
            .interakcje
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                if !ftyp.is_empty() && i.typ != ftyp {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                fold_str(&format!(
                    "{} {} {} {}",
                    i.email, i.podmiot, i.temat, i.wynik
                ))
                .contains(&needle)
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn current_len(&self) -> usize {
        match self.view {
            View::Podmioty => self.podmioty_idx().len(),
            View::Domeny => self.domeny_idx().len(),
            View::Przetargi => self.przetargi_idx().len(),
            View::Interakcje => self.interakcje_idx().len(),
            _ => 0,
        }
    }

    fn move_sel(&mut self, delta: i32, len: usize) {
        if len == 0 {
            return;
        }
        let vi = self.view.idx();
        let cur = self.sel[vi].min(len - 1) as i32;
        let n = (cur + delta).clamp(0, len as i32 - 1) as usize;
        self.sel[vi] = n;
        self.ensure_visible(len);
    }

    fn ensure_visible(&mut self, len: usize) {
        let vi = self.view.idx();
        let page = self.list_h.max(1);
        let sel = self.sel[vi].min(len.saturating_sub(1));
        let mut off = self.off[vi];
        if sel < off {
            off = sel;
        }
        if sel >= off + page {
            off = sel + 1 - page;
        }
        let maxoff = len.saturating_sub(page);
        if off > maxoff {
            off = maxoff;
        }
        self.off[vi] = off;
    }

    // -------------------------------------------------------------- klawisze ---

    fn handle_key(&mut self, o: &Ontology, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            self.quit = true;
            return;
        }
        if let Some(m) = self.modal.as_mut() {
            match k.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.modal = None,
                KeyCode::Up | KeyCode::Char('k') => m.scroll = m.scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => m.scroll += 1,
                KeyCode::PageUp => m.scroll = m.scroll.saturating_sub(10),
                KeyCode::PageDown => m.scroll += 10,
                KeyCode::Home | KeyCode::Char('g') => m.scroll = 0,
                _ => {}
            }
            return;
        }
        if self.search_active {
            match k.code {
                KeyCode::Enter => {
                    self.search_active = false;
                    self.reset_sel();
                }
                KeyCode::Esc => {
                    self.search.clear();
                    self.search_active = false;
                    self.reset_sel();
                }
                KeyCode::Backspace => {
                    self.search.pop();
                    self.reset_sel();
                }
                KeyCode::Char(c) => {
                    self.search.push(c);
                    self.reset_sel();
                }
                _ => {}
            }
            return;
        }
        if self.view == View::Zapytanie {
            match k.code {
                KeyCode::Enter => self.run_query(o),
                KeyCode::Esc => {
                    if self.query_input.is_empty() {
                        self.view = View::Pulpit;
                    } else {
                        self.query_input.clear();
                        self.query_result.clear();
                        self.query_error = None;
                        self.query_scroll = 0;
                    }
                }
                KeyCode::Backspace => {
                    self.query_input.pop();
                    self.query_hist_pos = None;
                }
                KeyCode::Up => self.hist_move(-1),
                KeyCode::Down => self.hist_move(1),
                KeyCode::PageUp => self.query_scroll = self.query_scroll.saturating_sub(10),
                KeyCode::PageDown => self.query_scroll += 10,
                KeyCode::Tab => {
                    let v = self.view.next(1);
                    self.switch_view(v);
                }
                KeyCode::BackTab => {
                    let v = self.view.next(-1);
                    self.switch_view(v);
                }
                KeyCode::Char(c) => {
                    self.query_input.push(c);
                    self.query_hist_pos = None;
                }
                _ => {}
            }
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.modal = Some(help_modal()),
            KeyCode::Char('r') => self.reload(o),
            KeyCode::Char(':') => self.switch_view(View::Zapytanie),
            KeyCode::Char('i') => {
                self.switch_view(View::Zapytanie);
                self.query_input = "internet ".into();
                self.query_hist_pos = None;
            }
            KeyCode::Char(c @ '1'..='7') => {
                let i = (c as u8 - b'1') as usize;
                self.switch_view(View::ALL[i]);
            }
            KeyCode::Tab => {
                let v = self.view.next(1);
                self.switch_view(v);
            }
            KeyCode::BackTab => {
                let v = self.view.next(-1);
                self.switch_view(v);
            }
            KeyCode::Char('/') => {
                if matches!(
                    self.view,
                    View::Podmioty | View::Domeny | View::Przetargi | View::Interakcje
                ) {
                    self.search_active = true;
                }
            }
            _ => self.handle_view_key(o, k),
        }
    }

    fn handle_view_key(&mut self, o: &Ontology, k: KeyEvent) {
        let len = self.current_len();
        let vi = self.view.idx();
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1, len),
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1, len),
            KeyCode::PageUp => self.move_sel(-(self.list_h.max(1) as i32), len),
            KeyCode::PageDown => self.move_sel(self.list_h.max(1) as i32, len),
            KeyCode::Home | KeyCode::Char('g') => {
                self.sel[vi] = 0;
                self.off[vi] = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                if len > 0 {
                    self.sel[vi] = len - 1;
                    self.ensure_visible(len);
                }
            }
            KeyCode::Enter => self.open_detail(o),
            KeyCode::Char('t') if self.view == View::Podmioty => {
                self.tier_filter = (self.tier_filter + 1) % 4;
                self.reset_sel();
            }
            KeyCode::Char('s') if self.view == View::Podmioty => {
                self.sort = (self.sort + 1) % 4;
                self.reset_sel();
            }
            KeyCode::Char('s') if self.view == View::Przetargi => {
                self.prz_sort = (self.prz_sort + 1) % 2;
                self.reset_sel();
            }
            KeyCode::Char('d') if self.view == View::Domeny => {
                self.dom_filter = (self.dom_filter + 1) % 4;
                self.reset_sel();
            }
            KeyCode::Char('f') if self.view == View::Interakcje => {
                self.inter_filter = (self.inter_filter + 1) % 4;
                self.reset_sel();
            }
            KeyCode::Char('c') => {
                self.search.clear();
                self.tier_filter = 0;
                self.dom_filter = 0;
                self.inter_filter = 0;
                self.reset_sel();
            }
            _ => {}
        }
    }

    fn open_detail(&mut self, o: &Ontology) {
        let vi = self.view.idx();
        let sel = self.sel[vi];
        let modal = match self.view {
            View::Podmioty => {
                let idx = self.podmioty_idx();
                idx.get(sel).map(|i| {
                    let p = &self.data.podmioty[*i];
                    Modal {
                        title: format!("{} · {} {} pkt", p.nazwa, p.tier(), p.score),
                        lines: podmiot_detail(o, p),
                        scroll: 0,
                    }
                })
            }
            View::Domeny => {
                let idx = self.domeny_idx();
                idx.get(sel).map(|i| {
                    let d = &self.data.domeny[*i];
                    Modal {
                        title: format!("Domena · {}", d.nazwa),
                        lines: domena_detail(o, &self.data, d),
                        scroll: 0,
                    }
                })
            }
            View::Przetargi => {
                let idx = self.przetargi_idx();
                idx.get(sel).map(|i| {
                    let t = &self.data.przetargi[*i];
                    Modal {
                        title: format!("Przetarg · {} pkt", t.score),
                        lines: przetarg_detail(t),
                        scroll: 0,
                    }
                })
            }
            View::Interakcje => {
                let idx = self.interakcje_idx();
                idx.get(sel).map(|i| {
                    let it = &self.data.interakcje[*i];
                    Modal {
                        title: format!("Interakcja · {}", it.typ),
                        lines: inter_detail(it),
                        scroll: 0,
                    }
                })
            }
            _ => None,
        };
        if let Some(m) = modal {
            self.modal = Some(m);
        }
    }

    fn run_query(&mut self, o: &Ontology) {
        let q = self.query_input.trim().to_string();
        if q.is_empty() {
            self.query_error = Some("puste zapytanie".into());
            self.query_result.clear();
            return;
        }
        if self.query_hist.last().map(|s| s.as_str()) != Some(q.as_str()) {
            self.query_hist.push(q.clone());
        }
        self.query_hist_pos = None;
        self.query_scroll = 0;
        // "person <imię nazwisko>" → publiczne ślady osoby (web + lokalna baza)
        if let Some(name) = crate::intel::person_query(&q) {
            self.query_result.clear();
            self.query_error = None;
            match crate::intel::person_search(o, name) {
                Ok(out) => {
                    self.query_result = out["traces"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|it| {
                                    format!(
                                        "{} | {} | {} | {}",
                                        it["title"].as_str().unwrap_or("-"),
                                        it["domain"].as_str().unwrap_or("-"),
                                        it["url"].as_str().unwrap_or(""),
                                        it["snippet"].as_str().unwrap_or("")
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let n = self.query_result.len();
                    if n == 0 {
                        self.query_error =
                            Some(format!("brak publicznych śladów w sieci dla: {name}"));
                    }
                    self.status = format!("person: „{name}” → {n} śladów (zapisane w tabeli slad)");
                    self.status_kind = if n > 0 { 1 } else { 0 };
                }
                Err(e) => {
                    self.query_result.clear();
                    self.query_error = Some(format!("błąd person: {e}"));
                }
            }
            return;
        }
        // "internet <fraza>" / "web <fraza>" → wyszukiwanie w sieci (DDG + DNS/WWW → ontologia)
        if let Some(phrase) = crate::intel::internet_query(&q) {
            self.query_result.clear();
            self.query_error = None;
            match crate::intel::internet_search(o, phrase) {
                Ok(out) => {
                    let items: Vec<serde_json::Value> =
                        out["items"].as_array().cloned().unwrap_or_default();
                    self.query_result = items
                        .iter()
                        .map(|it| {
                            let mx = if it["mx"].as_bool().unwrap_or(false) {
                                format!("MX:{}", it["mx_provider"].as_str().unwrap_or("tak"))
                            } else {
                                "brak-MX".into()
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
                            format!(
                                "{} | {} | {mx} {dmarc} {https}",
                                it["domain"].as_str().unwrap_or("-"),
                                it["title"].as_str().unwrap_or("")
                            )
                        })
                        .collect();
                    let n = self.query_result.len();
                    if n == 0 {
                        let why = out["web"]["error"]
                            .as_str()
                            .map(|e| format!("błąd wyszukiwarki: {e}"))
                            .unwrap_or_else(|| "brak wyników — spróbuj innej frazy".into());
                        self.query_error = Some(why);
                    }
                    self.reload(o);
                    self.status = format!("internet: „{phrase}” → {n} domen (zapisane w DB)");
                    self.status_kind = if n > 0 { 1 } else { 0 };
                }
                Err(e) => {
                    self.query_result.clear();
                    self.query_error = Some(format!("błąd internetu: {e}"));
                }
            }
            return;
        }
        match query::parse(&q) {
            Ok(parsed) => match query::run(o, &parsed) {
                Ok(rows) => {
                    self.status = format!("dQuery: {} wyników", rows.len());
                    self.status_kind = 1;
                    self.query_result = rows;
                    self.query_error = None;
                }
                Err(e) => {
                    self.query_result.clear();
                    self.query_error = Some(e);
                }
            },
            Err(e) => {
                self.query_result.clear();
                self.query_error = Some(e);
            }
        }
    }

    fn hist_move(&mut self, dir: i32) {
        if self.query_hist.is_empty() {
            return;
        }
        let cur = match self.query_hist_pos {
            Some(i) => i as i32,
            None => self.query_hist.len() as i32,
        };
        let next = (cur + dir).clamp(0, self.query_hist.len() as i32);
        if next >= self.query_hist.len() as i32 {
            self.query_hist_pos = None;
            self.query_input.clear();
        } else {
            self.query_hist_pos = Some(next as usize);
            self.query_input = self.query_hist[next as usize].clone();
        }
    }

    // ------------------------------------------------------------ render ---

    fn render(&mut self, o: &Ontology, w: usize, h: usize) -> Canvas {
        let mut c = Canvas::new(w, h);
        self.draw_header(&mut c);
        let body_y = 2i32;
        let body_h = (h as i32 - 3).max(1);
        match self.view {
            View::Pulpit => self.draw_pulpit(&mut c, 0, body_y, w as i32, body_h),
            View::Podmioty => self.draw_podmioty(&mut c, o, 0, body_y, w as i32, body_h),
            View::Domeny => self.draw_domeny(&mut c, o, 0, body_y, w as i32, body_h),
            View::Przetargi => self.draw_przetargi(&mut c, 0, body_y, w as i32, body_h),
            View::Interakcje => self.draw_interakcje(&mut c, 0, body_y, w as i32, body_h),
            View::Graf => self.draw_graf(&mut c, 0, body_y, w as i32, body_h),
            View::Zapytanie => self.draw_query(&mut c, 0, body_y, w as i32, body_h),
        }
        self.draw_footer(&mut c);
        if let Some(m) = &self.modal {
            draw_modal(&mut c, m);
        }
        c
    }

    fn draw_header(&self, c: &mut Canvas) {
        let w = c.w as i32;
        // wiersz 0: marka + baza + zegar
        c.fill_style(0, 0, w, 1, TEXT, PANEL2, false);
        c.put(0, 0, 2, " ▌", ACCENT, PANEL2, true);
        c.put(2, 0, 8, "SCRYER", WHITE, PANEL2, true);
        c.put(10, 0, 28, " Lead Intelligence", MUTED, PANEL2, false);
        let right = format!(
            "{}  ·  v{}  ·  DB: {} ",
            self.clock,
            env!("CARGO_PKG_VERSION"),
            self.db_label
        );
        let rlen = right.chars().count() as i32;
        if rlen < w - 30 {
            c.put_right(w - 1, 0, &right, MUTED, PANEL2, false);
        } else {
            c.put_right(w - 1, 0, &format!("{} ", self.clock), MUTED, PANEL2, false);
        }
        // wiersz 1: zakładki
        c.fill_style(0, 1, w, 1, MUTED, PANEL, false);
        let mut x = 1i32;
        for (i, v) in View::ALL.iter().enumerate() {
            let active = self.view == *v;
            let label = format!(" {} {} ", i + 1, v.title());
            let len = label.chars().count() as i32;
            if x + len >= w - 2 {
                break;
            }
            if active {
                c.fill_style(x, 1, len, 1, WHITE, SELECT, true);
                c.put(x, 1, len as usize, &label, WHITE, SELECT, true);
                c.put(x, 2, len as usize, "▔", ACCENT, PANEL, true);
                // podkreślenie aktywnej zakładki na krawędzi z body
                for k in 0..len {
                    c.set(x + k, 2, '─', ACCENT, BG, true);
                }
            } else {
                c.put(x, 1, len as usize, &label, MUTED, PANEL, false);
            }
            x += len + 1;
        }
        if self.view != View::Zapytanie {
            let hint = " : dQuery  ? pomoc  q wyjście ";
            if w - x > hint.chars().count() as i32 + 2 {
                c.put_right(w - 2, 1, hint, DIM, PANEL, false);
            }
        }
    }

    fn draw_footer(&self, c: &mut Canvas) {
        let w = c.w as i32;
        let y = c.h as i32 - 1;
        c.fill_style(0, y, w, 1, MUTED, PANEL2, false);
        if self.search_active {
            c.put(1, y, 10, "Szukaj: ", ACCENT, PANEL2, true);
            let shown = format!("{}█", self.search);
            let n = c.put(9, y, (w - 40).max(1) as usize, &shown, WHITE, PANEL2, true);
            if w - (9 + n as i32) > 30 {
                c.put(
                    10 + n as i32,
                    y,
                    30,
                    " Enter zatwierdź · Esc wyczyść",
                    MUTED,
                    PANEL2,
                    false,
                );
            }
            return;
        }
        let hints = match self.view {
            View::Pulpit => {
                " 1-7 widoki · Tab następny · : dQuery · r odśwież · ? pomoc · q wyjście"
            }
            View::Podmioty => {
                " ↑↓ wybór · Enter szczegóły · / szukaj · t tier · s sort · c czyść · r · ?"
            }
            View::Domeny => " ↑↓ wybór · Enter szczegóły · / szukaj · d filtr · c czyść · r · ?",
            View::Przetargi => " ↑↓ wybór · Enter szczegóły · / szukaj · s sort · r · ?",
            View::Interakcje => " ↑↓ wybór · Enter szczegóły · / szukaj · f typ · r · ?",
            View::Graf => " Tab widoki · 1-7 · r odśwież · : dQuery · ? pomoc · q wyjście",
            View::Zapytanie => {
                " Enter wykonaj · ↑↓ historia · PgUp/PgDn wyniki · Esc czyść/wyjdź · Ctrl+C wyjście"
            }
        };
        let status_len = self.status.chars().count() as i32;
        let hint_len = hints.chars().count() as i32;
        if status_len > 0 && w > hint_len + status_len + 4 {
            c.put(1, y, hint_len.max(0) as usize, hints, MUTED, PANEL2, false);
            let fg = match self.status_kind {
                1 => GREEN,
                2 => RED,
                _ => ACCENT,
            };
            c.put_right(w - 2, y, &format!("{} ", self.status), fg, PANEL2, false);
        } else {
            c.put(1, y, (w - 2).max(0) as usize, hints, MUTED, PANEL2, false);
        }
    }

    // ------------------------------------------------------------- pulpit ---

    fn draw_pulpit(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        if w < 44 || h < 8 {
            c.put(
                x + 1,
                y + 1,
                (w - 2) as usize,
                "Terminal za mały — powiększ okno.",
                MUTED,
                BG,
                false,
            );
            return;
        }
        let cnt = &self.data.counts;
        let cards = [
            (
                "PODMIOTY",
                fmt_num(cnt.podmioty),
                format!("HOT {} · WARM {} · COLD {}", cnt.hot, cnt.warm, cnt.cold),
                ACCENT,
            ),
            (
                "BRAK DMARC (MX)",
                fmt_num(cnt.bez_dmarc),
                format!("z {} domen z MX", cnt.domeny_mx),
                if cnt.bez_dmarc > 0 { RED } else { GREEN },
            ),
            (
                "MAILE WYSŁANE",
                fmt_num(cnt.maile_sent),
                format!("{} podmiotów · {} odp.", cnt.contacted, cnt.odpowiedzi),
                GREEN,
            ),
            (
                "PRZETARGI",
                fmt_num(cnt.przetargi),
                format!("interakcje: {}", cnt.interakcje),
                ACCENT2,
            ),
        ];
        let cols: i32 = if w >= 74 { 4 } else { 2 };
        let cw = (w - (cols - 1)) / cols;
        let rows = (cards.len() as i32 + cols - 1) / cols;
        let mut cy = y;
        for r in 0..rows {
            for k in 0..cols {
                let i = (r * cols + k) as usize;
                if i >= cards.len() {
                    break;
                }
                let (title, value, sub, accent) = &cards[i];
                let cx = x + k * (cw + 1);
                c.panel(cx, cy, cw, 4, "", *accent);
                c.put(
                    cx + 2,
                    cy + 1,
                    (cw - 4).max(0) as usize,
                    title,
                    MUTED,
                    PANEL,
                    true,
                );
                let sub_w =
                    (cw - 4).max(0) as usize - title.chars().count().min((cw - 6).max(0) as usize);
                if sub_w > sub.chars().count() + 1 {
                    c.put_right(cx + cw - 2, cy + 1, sub, MUTED, PANEL, false);
                }
                c.put(
                    cx + 2,
                    cy + 2,
                    (cw - 4).max(0) as usize,
                    value,
                    *accent,
                    PANEL,
                    true,
                );
                if cw >= 34 {
                    // akcentowy pasek po lewej krawędzi wartości
                    c.set(cx + 1, cy + 2, '▌', *accent, PANEL, false);
                }
            }
            cy += 5;
        }
        let rem_y = cy;
        let rem_h = (y + h) - rem_y;
        if rem_h < 5 {
            return;
        }
        let wide = w >= 100;
        let left_w = if wide { (w * 42 / 100).max(38) } else { w };
        if wide {
            let right_x = x + left_w + 1;
            let right_w = w - left_w - 1;
            self.draw_pulpit_left(c, x, rem_y, left_w, rem_h);
            self.draw_pulpit_right(c, right_x, rem_y, right_w, rem_h);
        } else {
            let top_h = (rem_h / 2).max(6);
            self.draw_pulpit_left(c, x, rem_y, w, top_h);
            if rem_h > top_h + 5 {
                self.draw_pulpit_right(c, x, rem_y + top_h + 1, w, rem_h - top_h - 1);
            } else {
                self.draw_pulpit_left(c, x, rem_y + top_h + 1, w, rem_h - top_h - 1);
            }
        }
    }

    fn draw_pulpit_left(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        let cnt = &self.data.counts;
        let tiers_h = 7i32.min(h);
        c.panel(x, y, w, tiers_h, "ROZKŁAD TIERÓW", ACCENT);
        let tiers = [
            ("HOT", cnt.hot, HOT),
            ("WARM", cnt.warm, WARM),
            ("COLD", cnt.cold, COLD),
        ];
        let total = (cnt.hot + cnt.warm + cnt.cold).max(1);
        let bar_w = (w - 22).clamp(6, 50);
        for (i, (name, n, col)) in tiers.iter().enumerate() {
            let ry = y + 1 + i as i32;
            c.put(x + 2, ry, 5, name, *col, PANEL, true);
            draw_bar(
                c,
                x + 9,
                ry,
                bar_w as usize,
                *n as f64 / total as f64,
                *col,
                PANEL,
            );
            let pct = (*n as f64 * 100.0 / total as f64).round() as i64;
            let label = format!("{:>5} · {:>3}%", fmt_num(*n), pct);
            c.put(
                x + 10 + bar_w,
                ry,
                (w - 11 - bar_w).max(0) as usize,
                &label,
                TEXT,
                PANEL,
                false,
            );
        }
        let mut cur = y + tiers_h;
        let mut left_h = h - tiers_h;
        if left_h <= 0 {
            return;
        }
        // podatność: HOT bez DMARC
        let attack_h = if left_h >= 14 && !self.data.attack.is_empty() {
            (self.data.attack.len() as i32 + 2)
                .clamp(4, 7)
                .min(left_h - 5)
        } else {
            0
        };
        if attack_h > 0 {
            c.panel(
                x,
                cur,
                w,
                attack_h,
                &format!("PODATNOŚĆ · HOT BEZ DMARC ({})", self.data.attack.len()),
                RED,
            );
            for (i, (org, dom)) in self
                .data
                .attack
                .iter()
                .take((attack_h - 2) as usize)
                .enumerate()
            {
                let ry = cur + 1 + i as i32;
                let n = c.put(
                    x + 2,
                    ry,
                    ((w - 12).max(4)) as usize,
                    org,
                    TEXT,
                    PANEL,
                    false,
                );
                let _ = n;
                c.put_right(x + w - 2, ry, dom, RED, PANEL, false);
            }
            cur += attack_h;
            left_h -= attack_h;
        }
        if left_h >= 4 {
            c.panel(x, cur, w, left_h, "SEKTORY", ACCENT2);
            let max_n = self
                .data
                .sectors
                .iter()
                .map(|(_, n)| *n)
                .max()
                .unwrap_or(1)
                .max(1);
            let rows = (left_h - 2).max(0) as usize;
            for (i, (sektor, n)) in self.data.sectors.iter().take(rows).enumerate() {
                let ry = cur + 1 + i as i32;
                let label = truncate(sektor, 16);
                c.put(x + 2, ry, 16, &label, TEXT, PANEL, false);
                let bar_w = (w - 2 - 16 - 10).clamp(4, 40) as usize;
                draw_bar(
                    c,
                    x + 19,
                    ry,
                    bar_w,
                    *n as f64 / max_n as f64,
                    ACCENT2,
                    PANEL,
                );
                c.put_right(
                    x + w - 2,
                    ry,
                    &format!("{:>6}", fmt_num(*n)),
                    MUTED,
                    PANEL,
                    false,
                );
            }
            if self.data.sectors.is_empty() {
                c.put(
                    x + 2,
                    cur + 1,
                    (w - 4).max(0) as usize,
                    "Brak danych",
                    DIM,
                    PANEL,
                    false,
                );
            }
        }
    }

    fn draw_pulpit_right(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        let top_h = (h / 2).clamp(6, 12).min(h - 5);
        c.panel(x, y, w, top_h, "TOP LEADY", HOT);
        let idx = self.podmioty_idx();
        let top_all: Vec<&PodmiotRow> = self.data.podmioty.iter().collect();
        let rows = (top_h - 2).max(0) as usize;
        for (i, p) in top_all.iter().take(rows).enumerate() {
            let ry = y + 1 + i as i32;
            c.put(x + 2, ry, 3, &format!("{}.", i + 1), MUTED, PANEL, false);
            let col = tier_color(p.tier());
            c.put(x + 5, ry, 4, &format!("{:>3}", p.score), col, PANEL, true);
            let name_w = (w - 5 - 6 - 14 - 6).max(6) as usize;
            c.put(x + 10, ry, name_w, &p.nazwa, TEXT, PANEL, false);
            let sx = x + 10 + name_w as i32 + 1;
            if sx + 14 < x + w - 1 {
                c.put(sx, ry, 13, &truncate(&p.sektor, 13), MUTED, PANEL, false);
            }
            if sx + 14 + 6 < x + w - 1 {
                c.put_right(x + w - 2, ry, p.tier(), col, PANEL, true);
            }
        }
        if top_all.is_empty() {
            c.put(
                x + 2,
                y + 1,
                (w - 4).max(0) as usize,
                "Brak podmiotów — zaimportuj dane: scryer-core import seed/leads-demo.json",
                MUTED,
                PANEL,
                false,
            );
        }
        let _ = idx;
        let ev_y = y + top_h + 1;
        let ev_h = h - top_h - 1;
        if ev_h < 3 {
            return;
        }
        c.panel(x, ev_y, w, ev_h, "OSTATNIE ZDARZENIA", ACCENT);
        let rows = (ev_h - 2).max(0) as usize;
        for (i, ev) in self.data.events.iter().take(rows).enumerate() {
            let ry = ev_y + 1 + i as i32;
            let kind_col = match ev.kind.as_str() {
                "MAIL" => ACCENT,
                "ODP" => GREEN,
                "AUD" => DIM,
                _ => AMBER,
            };
            c.put(x + 2, ry, 8, &fmt_ts(ev.ts)[5..16], MUTED, PANEL, false);
            c.put(x + 11, ry, 4, &ev.kind, kind_col, PANEL, true);
            let tw = (w - 11 - 4 - 2).max(4) as usize;
            let txt = truncate(&ev.text, tw);
            c.put(x + 16, ry, tw, &txt, TEXT, PANEL, false);
        }
        if self.data.events.is_empty() {
            c.put(
                x + 2,
                ev_y + 1,
                (w - 4).max(0) as usize,
                "Brak zdarzeń",
                DIM,
                PANEL,
                false,
            );
        }
    }

    // ------------------------------------------------------------ podmioty ---

    fn draw_podmioty(&mut self, c: &mut Canvas, o: &Ontology, x: i32, y: i32, w: i32, h: i32) {
        let idx = self.podmioty_idx();
        let vi = View::Podmioty.idx();
        let total = self.data.podmioty.len();
        let tier_lbl = ["WSZYSTKIE", "HOT", "WARM", "COLD"][self.tier_filter as usize];
        let sort_lbl = ["SCORE", "POP", "NAZWA", "MAILE"][self.sort as usize];
        let chips = vec![
            (format!("Tier: {tier_lbl} (t)"), tier_color(tier_lbl)),
            (format!("Sort: {sort_lbl} (s)"), ACCENT2),
            (
                if self.search.is_empty() {
                    "Szukaj: — (/)".to_string()
                } else {
                    format!("Szukaj: {} (/)", self.search)
                },
                ACCENT,
            ),
        ];
        draw_toolbar(c, x, y, w, &chips, &format!("{} / {}", idx.len(), total));
        let pan_y = y + 1;
        let pan_h = h - 1;
        if pan_h < 4 {
            return;
        }
        let wide = w >= 112;
        let list_w = if wide { (w * 62 / 100).max(64) } else { w };
        let list_h = pan_h - 3;
        self.list_h = list_h.max(1) as usize;
        self.ensure_visible(idx.len());
        let off = self.off[vi];
        let sel = self.sel[vi].min(idx.len().saturating_sub(1));

        c.panel(x, pan_y, list_w, pan_h, "PODMIOTY", ACCENT);
        let usable = (list_w - 2).max(10) as usize;
        let narrow = usable < 74;
        let mut cols = vec![
            Col {
                title: "",
                w: 1,
                right: false,
            },
            Col {
                title: "SCORE",
                w: 5,
                right: true,
            },
            Col {
                title: "TIER",
                w: 4,
                right: false,
            },
            Col {
                title: "NAZWA",
                w: 10,
                right: false,
            },
        ];
        let fixed_rest = 1 + 1 + 5 + 1 + 4 + 1; // cursor, score, tier + gap
        let mut tail: Vec<Col> = Vec::new();
        if !narrow {
            tail.push(Col {
                title: "SEKTOR",
                w: 13,
                right: false,
            });
            tail.push(Col {
                title: "MIASTO",
                w: 14,
                right: false,
            });
        }
        tail.push(Col {
            title: "POP",
            w: 8,
            right: true,
        });
        tail.push(Col {
            title: "D",
            w: 3,
            right: true,
        });
        tail.push(Col {
            title: "M",
            w: 3,
            right: true,
        });
        let tail_sum: usize = tail.iter().map(|c| c.w + 1).sum();
        let name_w = usable.saturating_sub(fixed_rest + tail_sum).max(8);
        cols[3].w = name_w;
        cols.extend(tail);

        let hx = x + 1;
        let hy = pan_y + 1;
        let header: Vec<Txt> = cols
            .iter()
            .map(|cc| Txt::new(cc.title, MUTED, true))
            .collect();
        draw_row(c, hx, hy, &cols, &header, PANEL, false, false, usable);

        let row_y0 = pan_y + 2;
        let rows = (pan_h - 3).max(0) as usize;
        if idx.is_empty() {
            c.put(
                x + 2,
                row_y0,
                (list_w - 4).max(0) as usize,
                "Brak wyników — zmień filtr (c czyści) lub zaimportuj dane",
                MUTED,
                PANEL,
                false,
            );
        }
        for (vis_i, &ri) in idx.iter().skip(off).take(rows).enumerate() {
            let p = &self.data.podmioty[ri];
            let ry = row_y0 + vis_i as i32;
            let selected = off + vis_i == sel;
            let tcol = tier_color(p.tier());
            let mut cells = vec![
                Txt::new("", MUTED, false),
                Txt::new(format!("{}", p.score), tcol, true),
                Txt::new(p.tier(), tcol, true),
                Txt::new(&p.nazwa, TEXT, false),
            ];
            if !narrow {
                cells.push(Txt::new(&p.sektor, MUTED, false));
                cells.push(Txt::new(&p.miasto, MUTED, false));
            }
            cells.push(Txt::new(fmt_num(p.pop), TEXT, false));
            cells.push(Txt::new(p.domeny_n.to_string(), MUTED, false));
            cells.push(Txt::new(
                p.maile.to_string(),
                if p.maile > 0 { GREEN } else { DIM },
                false,
            ));
            draw_row(c, hx, ry, &cols, &cells, SELECT, selected, true, usable);
        }
        draw_scrollbar(
            c,
            x + list_w - 1,
            pan_y + 2,
            rows as i32,
            idx.len(),
            off,
            SELECT,
        );

        if wide {
            let dx = x + list_w + 1;
            let dw = w - list_w - 1;
            c.panel(dx, pan_y, dw, pan_h, "SZCZEGÓŁY", BORDER);
            if let Some(&ri) = idx.get(sel) {
                let p = &self.data.podmioty[ri];
                let lines = podmiot_detail(o, p);
                draw_detail_in_panel(c, dx, pan_y, dw, pan_h, &lines, 0);
            }
        }
    }

    // -------------------------------------------------------------- domeny ---

    fn draw_domeny(&mut self, c: &mut Canvas, o: &Ontology, x: i32, y: i32, w: i32, h: i32) {
        let idx = self.domeny_idx();
        let vi = View::Domeny.idx();
        let total = self.data.domeny.len();
        let f_lbl = ["WSZYSTKIE", "BRAK DMARC", "BRAK SPF", "BRAK MX"][self.dom_filter as usize];
        let f_col = match self.dom_filter {
            1 | 2 => RED,
            3 => AMBER,
            _ => ACCENT,
        };
        let chips = vec![
            (format!("Filtr: {f_lbl} (d)"), f_col),
            (
                if self.search.is_empty() {
                    "Szukaj: — (/)".to_string()
                } else {
                    format!("Szukaj: {} (/)", self.search)
                },
                ACCENT,
            ),
        ];
        draw_toolbar(c, x, y, w, &chips, &format!("{} / {}", idx.len(), total));
        let pan_y = y + 1;
        let pan_h = h - 1;
        if pan_h < 4 {
            return;
        }
        let wide = w >= 112;
        let list_w = if wide { (w * 62 / 100).max(64) } else { w };
        let rows = (pan_h - 3).max(0) as usize;
        self.list_h = rows.max(1);
        self.ensure_visible(idx.len());
        let off = self.off[vi];
        let sel = self.sel[vi].min(idx.len().saturating_sub(1));

        c.panel(x, pan_y, list_w, pan_h, "DOMENY", ACCENT);
        let usable = (list_w - 2).max(10) as usize;
        let narrow = usable < 72;
        let mut tail: Vec<Col> = vec![
            Col {
                title: "MX",
                w: 3,
                right: false,
            },
            Col {
                title: "SPF",
                w: 4,
                right: false,
            },
            Col {
                title: "DMARC",
                w: 8,
                right: false,
            },
        ];
        if !narrow {
            tail.push(Col {
                title: "PROVIDER",
                w: 16,
                right: false,
            });
        }
        let tail_sum: usize = tail.iter().map(|cc| cc.w + 1).sum();
        // stałe: kursor 1 + gap, DOMENA i PODMIOT dzielą resztę
        let flex = usable.saturating_sub(1 + 1 + tail_sum).max(16);
        let dom_w = (flex * 55 / 100).max(10);
        let pod_w = flex.saturating_sub(dom_w + 1).max(8);
        let mut cols = vec![
            Col {
                title: "",
                w: 1,
                right: false,
            },
            Col {
                title: "DOMENA",
                w: dom_w,
                right: false,
            },
            Col {
                title: "PODMIOT",
                w: pod_w,
                right: false,
            },
        ];
        cols.extend(tail);
        let hx = x + 1;
        let hy = pan_y + 1;
        let header: Vec<Txt> = cols
            .iter()
            .map(|cc| Txt::new(cc.title, MUTED, true))
            .collect();
        draw_row(c, hx, hy, &cols, &header, PANEL, false, false, usable);
        let row_y0 = pan_y + 2;
        if idx.is_empty() {
            c.put(
                x + 2,
                row_y0,
                (list_w - 4).max(0) as usize,
                "Brak wyników — zmień filtr (c czyści)",
                MUTED,
                PANEL,
                false,
            );
        }
        for (vis_i, &ri) in idx.iter().skip(off).take(rows).enumerate() {
            let d = &self.data.domeny[ri];
            let ry = row_y0 + vis_i as i32;
            let selected = off + vis_i == sel;
            let mx = Txt::new(
                if d.mx { "✓" } else { "—" },
                if d.mx { GREEN } else { DIM },
                false,
            );
            let spf_ok = !d.spf.trim().is_empty();
            let spf = Txt::new(
                if spf_ok { "✓" } else { "brak" },
                if spf_ok { GREEN } else { AMBER },
                false,
            );
            let dm_ok = !d.dmarc.trim().is_empty();
            let dmarc = Txt::new(
                if dm_ok { "✓" } else { "BRAK" },
                if dm_ok { GREEN } else { RED },
                true,
            );
            let mut cells = vec![
                Txt::new("", MUTED, false),
                Txt::new(&d.nazwa, TEXT, false),
                Txt::new(&d.podmiot, MUTED, false),
                mx,
                spf,
                dmarc,
            ];
            if !narrow {
                cells.push(Txt::new(&d.provider, MUTED, false));
            }
            draw_row(c, hx, ry, &cols, &cells, SELECT, selected, true, usable);
        }
        draw_scrollbar(
            c,
            x + list_w - 1,
            pan_y + 2,
            rows as i32,
            idx.len(),
            off,
            SELECT,
        );

        if wide {
            let dx = x + list_w + 1;
            let dw = w - list_w - 1;
            c.panel(dx, pan_y, dw, pan_h, "SZCZEGÓŁY", BORDER);
            if let Some(&ri) = idx.get(sel) {
                let d = &self.data.domeny[ri];
                let lines = domena_detail(o, &self.data, d);
                draw_detail_in_panel(c, dx, pan_y, dw, pan_h, &lines, 0);
            }
        }
    }

    // ------------------------------------------------------------ przetargi ---

    fn draw_przetargi(&mut self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        let idx = self.przetargi_idx();
        let vi = View::Przetargi.idx();
        let sort_lbl = ["SCORE", "DEADLINE"][self.prz_sort as usize];
        let chips = vec![
            (format!("Sort: {sort_lbl} (s)"), ACCENT2),
            (
                if self.search.is_empty() {
                    "Szukaj: — (/)".to_string()
                } else {
                    format!("Szukaj: {} (/)", self.search)
                },
                ACCENT,
            ),
        ];
        draw_toolbar(
            c,
            x,
            y,
            w,
            &chips,
            &format!("{} / {}", idx.len(), self.data.przetargi.len()),
        );
        let pan_y = y + 1;
        let pan_h = h - 1;
        if pan_h < 4 {
            return;
        }
        let rows = (pan_h - 3).max(0) as usize;
        self.list_h = rows.max(1);
        self.ensure_visible(idx.len());
        let off = self.off[vi];
        let sel = self.sel[vi].min(idx.len().saturating_sub(1));
        c.panel(x, pan_y, w, pan_h, "PRZETARGI (BZP)", ACCENT);
        let usable = (w - 2).max(10) as usize;
        let narrow = usable < 86;
        let mut tail: Vec<Col> = Vec::new();
        if !narrow {
            tail.push(Col {
                title: "CPV",
                w: 10,
                right: false,
            });
            tail.push(Col {
                title: "DEADLINE",
                w: 12,
                right: false,
            });
        }
        tail.push(Col {
            title: "STATUS",
            w: 8,
            right: false,
        });
        let tail_sum: usize = tail.iter().map(|cc| cc.w + 1).sum();
        let fixed = 1 + 1 + 4 + 1 + 4 + 1; // kursor, score, tier + gap
        let flex = usable.saturating_sub(fixed + tail_sum).max(16);
        let tytul_w = (flex * 58 / 100).max(10);
        let org_w = flex.saturating_sub(tytul_w + 1).max(8);
        let mut cols = vec![
            Col {
                title: "",
                w: 1,
                right: false,
            },
            Col {
                title: "SCR",
                w: 4,
                right: true,
            },
            Col {
                title: "TIER",
                w: 4,
                right: false,
            },
            Col {
                title: "TYTUŁ",
                w: tytul_w,
                right: false,
            },
            Col {
                title: "ORG",
                w: org_w,
                right: false,
            },
        ];
        cols.extend(tail);
        let hx = x + 1;
        let hy = pan_y + 1;
        let header: Vec<Txt> = cols
            .iter()
            .map(|cc| Txt::new(cc.title, MUTED, true))
            .collect();
        draw_row(c, hx, hy, &cols, &header, PANEL, false, false, usable);
        let row_y0 = pan_y + 2;
        if idx.is_empty() {
            c.put(
                x + 2,
                row_y0,
                (w - 4).max(0) as usize,
                "Brak przetargów — zaimportuj dane BZP/briefs",
                MUTED,
                PANEL,
                false,
            );
        }
        for (vis_i, &ri) in idx.iter().skip(off).take(rows).enumerate() {
            let t = &self.data.przetargi[ri];
            let ry = row_y0 + vis_i as i32;
            let selected = off + vis_i == sel;
            let tier = tier_of(t.score);
            let col = tier_color(tier);
            let mut cells = vec![
                Txt::new("", MUTED, false),
                Txt::new(t.score.to_string(), col, true),
                Txt::new(tier, col, true),
                Txt::new(&t.tytul, TEXT, false),
                Txt::new(&t.org, MUTED, false),
            ];
            if !narrow {
                cells.push(Txt::new(&t.cpv, MUTED, false));
                cells.push(Txt::new(&t.deadline, AMBER, false));
            }
            cells.push(Txt::new(
                &t.status,
                if t.status == "nowy" { ACCENT } else { MUTED },
                false,
            ));
            draw_row(c, hx, ry, &cols, &cells, SELECT, selected, true, usable);
        }
        draw_scrollbar(c, x + w - 1, pan_y + 2, rows as i32, idx.len(), off, SELECT);
    }

    // ----------------------------------------------------------- interakcje ---

    fn draw_interakcje(&mut self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        let idx = self.interakcje_idx();
        let vi = View::Interakcje.idx();
        let f_lbl =
            ["WSZYSTKIE", "email_sent", "email_recv", "notatka"][self.inter_filter as usize];
        let chips = vec![
            (format!("Typ: {f_lbl} (f)"), ACCENT2),
            (
                if self.search.is_empty() {
                    "Szukaj: — (/)".to_string()
                } else {
                    format!("Szukaj: {} (/)", self.search)
                },
                ACCENT,
            ),
        ];
        draw_toolbar(
            c,
            x,
            y,
            w,
            &chips,
            &format!("{} / {}", idx.len(), self.data.interakcje.len()),
        );
        let pan_y = y + 1;
        let pan_h = h - 1;
        if pan_h < 4 {
            return;
        }
        let rows = (pan_h - 3).max(0) as usize;
        self.list_h = rows.max(1);
        self.ensure_visible(idx.len());
        let off = self.off[vi];
        let sel = self.sel[vi].min(idx.len().saturating_sub(1));
        c.panel(x, pan_y, w, pan_h, "INTERAKCJE · TIMELINE", ACCENT);
        let usable = (w - 2).max(10) as usize;
        let narrow = usable < 90;
        let fixed = 1 + 1 + 16 + 1 + 12 + 1 + 8 + 1; // kursor, data, typ, wynik
        let mut cols = vec![
            Col {
                title: "",
                w: 1,
                right: false,
            },
            Col {
                title: "DATA (UTC)",
                w: 16,
                right: false,
            },
            Col {
                title: "TYP",
                w: 12,
                right: false,
            },
            Col {
                title: "EMAIL",
                w: 20,
                right: false,
            },
            Col {
                title: "PODMIOT",
                w: 20,
                right: false,
            },
            Col {
                title: "WYNIK",
                w: 8,
                right: false,
            },
            Col {
                title: "TEMAT",
                w: 16,
                right: false,
            },
        ];
        let email_w = ((usable.saturating_sub(fixed)) * 40 / 100).max(12);
        let pod_w = ((usable.saturating_sub(fixed)) * 32 / 100).max(10);
        cols[3].w = email_w;
        cols[4].w = pod_w;
        let used: usize = cols.iter().map(|cc| cc.w + 1).sum();
        cols[6].w = usable.saturating_sub(used.saturating_sub(1)).max(6);
        if narrow {
            // wąsko: zostaw data, typ, email, wynik, temat (bez podmiotu)
            cols.remove(4);
            let used2: usize = cols.iter().map(|cc| cc.w + 1).sum();
            cols[5].w = usable.saturating_sub(used2.saturating_sub(1)).max(6);
        }
        let hx = x + 1;
        let hy = pan_y + 1;
        let header: Vec<Txt> = cols
            .iter()
            .map(|cc| Txt::new(cc.title, MUTED, true))
            .collect();
        draw_row(c, hx, hy, &cols, &header, PANEL, false, false, usable);
        let row_y0 = pan_y + 2;
        if idx.is_empty() {
            c.put(
                x + 2,
                row_y0,
                (w - 4).max(0) as usize,
                "Brak interakcji",
                MUTED,
                PANEL,
                false,
            );
        }
        for (vis_i, &ri) in idx.iter().skip(off).take(rows).enumerate() {
            let it = &self.data.interakcje[ri];
            let ry = row_y0 + vis_i as i32;
            let selected = off + vis_i == sel;
            let (tcol, wcol) = match it.wynik.as_str() {
                "odpowiedziano" => (GREEN, GREEN),
                "optout" => (RED, RED),
                "pilot" => (ACCENT2, ACCENT2),
                _ => (ACCENT, MUTED),
            };
            let tcol = if it.typ == "email_sent" { tcol } else { AMBER };
            let mut cells = vec![
                Txt::new("", MUTED, false),
                Txt::new(fmt_ts(it.ts), MUTED, false),
                Txt::new(&it.typ, tcol, true),
            ];
            if !narrow {
                cells.push(Txt::new(&it.email, TEXT, false));
                cells.push(Txt::new(&it.podmiot, MUTED, false));
            } else {
                cells.push(Txt::new(&it.email, TEXT, false));
            }
            cells.push(Txt::new(&it.wynik, wcol, false));
            cells.push(Txt::new(&it.temat, TEXT, false));
            draw_row(c, hx, ry, &cols, &cells, SELECT, selected, true, usable);
        }
        draw_scrollbar(c, x + w - 1, pan_y + 2, rows as i32, idx.len(), off, SELECT);
    }

    // ----------------------------------------------------------------- graf ---

    fn draw_graf(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        let g = &self.data.graph;
        if h < 8 {
            return;
        }
        let stats = [
            ("WĘZŁY", g.nodes.to_string(), ACCENT),
            ("KRAWĘDZIE", g.edges.to_string(), ACCENT2),
            ("KOMPONENTY", g.components.to_string(), TEXT),
            ("NAJWIĘKSZY", g.largest.to_string(), TEXT),
            (
                "MOSTY",
                g.bridges.len().to_string(),
                if g.bridges.is_empty() { GREEN } else { AMBER },
            ),
            ("HUBY INFRA", g.hubs.len().to_string(), ACCENT2),
        ];
        let cw = (w - 5) / 6;
        for (i, (t, v, col)) in stats.iter().enumerate() {
            let cx = x + i as i32 * (cw + 1);
            c.panel(cx, y, cw, 4, "", *col);
            c.put(
                cx + 2,
                y + 1,
                (cw - 4).max(0) as usize,
                t,
                MUTED,
                PANEL,
                true,
            );
            c.put(
                cx + 2,
                y + 2,
                (cw - 4).max(0) as usize,
                v,
                *col,
                PANEL,
                true,
            );
        }
        let by = y + 5;
        let bh = h - 5;
        if bh < 4 {
            return;
        }
        let left_w = if w >= 100 { (w * 48 / 100).max(40) } else { w };
        if w >= 100 {
            draw_hubs(c, x, by, left_w, bh, g);
            draw_bridges(c, x + left_w + 1, by, w - left_w - 1, bh, g);
        } else {
            let half = (bh - 1) / 2;
            draw_hubs(c, x, by, w, half, g);
            draw_bridges(c, x, by + half + 1, w, bh - half - 1, g);
        }
    }

    // ------------------------------------------------------------ zapytanie ---

    fn draw_query(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        // podpowiedzi / gramatyka
        let hint_h = 9i32.min(h / 3);
        if hint_h >= 4 {
            c.panel(
                x,
                y,
                w,
                hint_h,
                "JĘZYK ZAPYTAŃ DECYZYJNYCH (dQuery)",
                ACCENT2,
            );
            let hints = [
                "podmioty[tier=HOT] domeny[dmarc=brak] limit 20",
                "domeny[dmarc=brak,spf=brak] limit 30",
                "przetargi[cpv=72*,status=nowy] limit 20",
                "podmioty[sektor=wodociagi] !interakcje[email_sent,since=30d]",
                "interakcje[typ=email_sent,since=7d] limit 50",
                "internet wodociagi szczecin — szukaj w sieci (DDG/Bing + DNS/WWW → DB)",
                "person Jan Kowalski — publiczne ślady osoby (web + baza)",
            ];
            for (i, htxt) in hints.iter().take((hint_h - 2).max(0) as usize).enumerate() {
                c.put(
                    x + 2,
                    y + 1 + i as i32,
                    (w - 4).max(0) as usize,
                    &format!("› {htxt}"),
                    TEXT,
                    PANEL,
                    false,
                );
            }
        }
        let in_y = y + hint_h + (if hint_h > 0 { 1 } else { 0 });
        let in_h = 3i32;
        if in_y + in_h + 3 > y + h {
            c.put(
                x + 1,
                in_y,
                (w - 2) as usize,
                "Za mały terminal",
                MUTED,
                BG,
                false,
            );
            return;
        }
        c.panel(x, in_y, w, in_h, "ZAPYTANIE", ACCENT);
        c.put(x + 2, in_y + 1, 2, "❯", ACCENT, PANEL, true);
        let shown = if self.query_input.is_empty() {
            "wpisz zapytanie i naciśnij Enter…".to_string()
        } else {
            self.query_input.clone()
        };
        let fg = if self.query_input.is_empty() {
            DIM
        } else {
            WHITE
        };
        let n = c.put(
            x + 4,
            in_y + 1,
            (w - 8).max(1) as usize,
            &shown,
            fg,
            PANEL,
            true,
        );
        if !self.query_input.is_empty() {
            c.set(x + 4 + n as i32, in_y + 1, '█', ACCENT, PANEL, false);
        }

        let res_y = in_y + in_h + 1;
        let res_h = (y + h) - res_y;
        if res_h < 3 {
            return;
        }
        if let Some(err) = &self.query_error {
            c.panel(x, res_y, w, res_h, "BŁĄD ZAPYTANIA", RED);
            c.put(
                x + 2,
                res_y + 1,
                (w - 4).max(0) as usize,
                err,
                RED,
                PANEL,
                false,
            );
            return;
        }
        c.panel(
            x,
            res_y,
            w,
            res_h,
            &format!("WYNIKI ({})", self.query_result.len()),
            ACCENT,
        );
        let rows = (res_h - 2).max(0) as usize;
        let max_scroll = self.query_result.len().saturating_sub(rows);
        let scroll = self.query_scroll.min(max_scroll);
        if self.query_result.is_empty() {
            c.put(
                x + 2,
                res_y + 1,
                (w - 4).max(0) as usize,
                "Brak wyników — wpisz zapytanie powyżej i naciśnij Enter",
                MUTED,
                PANEL,
                false,
            );
        }
        for (i, row) in self.query_result.iter().skip(scroll).take(rows).enumerate() {
            let ry = res_y + 1 + i as i32;
            c.put(x + 2, ry, 1, "·", ACCENT, PANEL, true);
            let parts: Vec<&str> = row.split(" | ").collect();
            let inner = (w - 5).max(1) as usize;
            if parts.len() <= 1 {
                c.put(x + 4, ry, inner, row, TEXT, PANEL, false);
            } else {
                let cw = (inner / parts.len()).max(4);
                for (pi, part) in parts.iter().enumerate() {
                    let px = x + 4 + pi as i32 * cw as i32;
                    if px >= x + w - 2 {
                        break;
                    }
                    let col = if pi == 0 { TEXT } else { MUTED };
                    c.put(px, ry, cw.saturating_sub(2), part, col, PANEL, false);
                }
            }
        }
        draw_scrollbar(
            c,
            x + w - 1,
            res_y + 1,
            rows as i32,
            self.query_result.len(),
            scroll,
            SELECT,
        );
    }
}

// ------------------------------------------------------------- rysowanie ---

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max <= 1 {
        return "…".chars().take(max).collect();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn draw_bar(c: &mut Canvas, x: i32, y: i32, w: usize, frac: f64, fg: Rgb, bg: Rgb) {
    let filled = ((frac.clamp(0.0, 1.0)) * w as f64).round() as usize;
    for i in 0..w {
        let ch = if i < filled { '█' } else { '░' };
        let col = if i < filled { fg } else { DIM };
        c.set(x + i as i32, y, ch, col, bg, false);
    }
}

fn draw_toolbar(c: &mut Canvas, x: i32, y: i32, w: i32, chips: &[(String, Rgb)], right: &str) {
    c.fill_style(x, y, w, 1, MUTED, PANEL2, false);
    let mut cx = x + 1;
    for (label, col) in chips {
        let s = format!(" {label} ");
        let n = s.chars().count() as i32;
        if cx + n >= x + w - right.chars().count() as i32 - 2 {
            break;
        }
        c.put(cx, y, n as usize, &s, *col, PANEL2, true);
        cx += n + 1;
        c.put(cx - 1, y, 1, "│", DIM, PANEL2, false);
    }
    c.put_right(x + w - 2, y, &format!("{right} "), MUTED, PANEL2, false);
}

struct Col {
    title: &'static str,
    w: usize,
    right: bool,
}

#[derive(Clone)]
struct Txt {
    s: String,
    fg: Rgb,
    bold: bool,
}

impl Txt {
    fn new(s: impl Into<String>, fg: Rgb, bold: bool) -> Self {
        Self {
            s: s.into(),
            fg,
            bold,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    c: &mut Canvas,
    x: i32,
    y: i32,
    cols: &[Col],
    cells: &[Txt],
    sel_bg: Rgb,
    selected: bool,
    accent_bar: bool,
    usable: usize,
) {
    let bg = if selected { sel_bg } else { PANEL };
    c.fill_style(x, y, usable as i32, 1, TEXT, bg, false);
    let mut cx = x;
    for (i, col) in cols.iter().enumerate() {
        if i == 0 && accent_bar && selected {
            c.put(cx, y, 1, "▌", ACCENT, bg, true);
        }
        let default = Txt::new("", TEXT, false);
        let txt = cells.get(i).unwrap_or(&default);
        let fg = if selected && txt.fg == MUTED {
            TEXT
        } else {
            txt.fg
        };
        let bold = txt.bold || selected;
        let avail = col.w.min(usable.saturating_sub((cx - x) as usize));
        if avail == 0 {
            break;
        }
        let len = txt.s.chars().count();
        if col.right {
            let pad = col.w.saturating_sub(len) as i32;
            if pad < avail as i32 {
                c.put(
                    cx + pad,
                    y,
                    (avail as i32 - pad) as usize,
                    &txt.s,
                    fg,
                    bg,
                    bold,
                );
            }
        } else {
            c.put(cx, y, avail, &txt.s, fg, bg, bold);
        }
        cx += col.w as i32 + 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_scrollbar(c: &mut Canvas, x: i32, y: i32, h: i32, total: usize, off: usize, col: Rgb) {
    if h <= 0 || total == 0 || total <= h as usize {
        return;
    }
    let hh = h as usize;
    let thumb = ((hh * hh) / total).max(1);
    let max_off = total.saturating_sub(hh).max(1);
    let pos = (off.min(max_off) * (hh - thumb)) / max_off;
    for i in 0..hh {
        let ch = if i >= pos && i < pos + thumb {
            '█'
        } else {
            '│'
        };
        let fg = if i >= pos && i < pos + thumb {
            col
        } else {
            DIM
        };
        c.set(x, y + i as i32, ch, fg, PANEL, false);
    }
}

fn draw_detail_in_panel(
    c: &mut Canvas,
    px: i32,
    py: i32,
    pw: i32,
    ph: i32,
    lines: &[Line],
    scroll: usize,
) {
    let inner_w = (pw - 4).max(1) as usize;
    let inner_h = (ph - 2).max(1) as usize;
    let wrapped = wrap_lines(lines, inner_w);
    for (i, l) in wrapped.iter().skip(scroll).take(inner_h).enumerate() {
        c.put(
            px + 2,
            py + 1 + i as i32,
            inner_w,
            &l.text,
            l.fg,
            PANEL,
            l.bold,
        );
    }
}

fn draw_modal(c: &mut Canvas, m: &Modal) {
    let max_w = (c.w as i32 - 4).max(20);
    let cw = 104i32.min(max_w);
    let max_h = (c.h as i32 - 4).max(6);
    let ch = 30i32.min(max_h);
    let x = (c.w as i32 - cw) / 2;
    let y = (c.h as i32 - ch) / 2;
    // cień
    c.fill_style(x + 2, y + 1, cw, ch, DIM, Rgb(4, 6, 10), false);
    c.panel(x, y, cw, ch, &m.title, ACCENT);
    let inner_w = (cw - 4).max(1) as usize;
    let inner_h = (ch - 3).max(1) as usize;
    let wrapped = wrap_lines(&m.lines, inner_w);
    let max_scroll = wrapped.len().saturating_sub(inner_h);
    let scroll = m.scroll.min(max_scroll);
    for (i, l) in wrapped.iter().skip(scroll).take(inner_h).enumerate() {
        c.put(
            x + 2,
            y + 1 + i as i32,
            inner_w,
            &l.text,
            l.fg,
            PANEL,
            l.bold,
        );
    }
    let hint = format!(
        " ↑↓ przewijanie {}/{} · Esc zamknij ",
        scroll + 1,
        max_scroll + 1
    );
    let hl = hint.chars().count() as i32;
    if cw > hl + 4 {
        c.put(
            x + cw - hl - 2,
            y + ch - 1,
            hl as usize,
            &hint,
            MUTED,
            PANEL,
            false,
        );
    }
}

// ------------------------------------------------------------- szczegóły ---

fn podmiot_detail(o: &Ontology, p: &PodmiotRow) -> Vec<Line> {
    let notatki = o.notatki_for(p.id).unwrap_or_default();
    let sygnaly = o.sygnaly_for(p.id).unwrap_or_default();
    let tcol = tier_color(p.tier());
    let mut out =
        vec![
            ln(
                format!("{}  ·  {} ({} pkt)", p.nazwa, p.tier(), p.score),
                tcol,
                true,
            ),
            ln(
                format!(
                    "NIP: {}   |   sektor: {}   |   KSC: {}",
                    if p.nip.is_empty() { "—" } else { &p.nip },
                    if p.sektor.is_empty() {
                        "—"
                    } else {
                        &p.sektor
                    },
                    if p.ksc.is_empty() { "—" } else { &p.ksc }
                ),
                TEXT,
                false,
            ),
            ln(
                format!(
                "Miasto: {} ({})   |   POP: {}   |   domeny: {}   |   osoby: {}   |   maile: {}",
                if p.miasto.is_empty() { "—" } else { &p.miasto },
                if p.wojewodztwo.is_empty() { "—" } else { &p.wojewodztwo },
                fmt_num(p.pop),
                p.domeny_n,
                p.osoby_n,
                p.maile
            ),
                TEXT,
                false,
            ),
        ];
    if p.last_ts > 0 {
        out.push(ln(
            format!(
                "Ostatni kontakt: {} ({})",
                fmt_ts(p.last_ts),
                fmt_ago(p.last_ts)
            ),
            MUTED,
            false,
        ));
    }
    if !p.opis.is_empty() {
        out.push(ln("", TEXT, false));
        out.push(ln(format!("Opis: {}", p.opis), TEXT, false));
    }
    let c = o.conn();
    out.push(ln("", TEXT, false));
    out.push(ln(format!("▸ DOMENY ({})", p.domeny_n), ACCENT, true));
    if let Ok(mut st) = c.prepare(
        "SELECT nazwa, COALESCE(mx,0), COALESCE(spf,''), COALESCE(dmarc,''), COALESCE(mx_provider,'')
         FROM domena WHERE podmiot_id=?1 ORDER BY nazwa",
    ) {
        if let Ok(rows) = st.query_map(params![p.id], |r| {
            Ok((
                qs(r, 0),
                qi(r, 1) != 0,
                qs(r, 2),
                qs(r, 3),
                qs(r, 4),
            ))
        }) {
            let mut any = false;
            for (nazwa, mx, spf, dmarc, prov) in rows.filter_map(|r| r.ok()) {
                any = true;
                out.push(ln(format!("  {nazwa}"), WHITE, false));
                out.push(ln(
                    format!(
                        "    MX: {}  ·  SPF: {}  ·  DMARC: {}  ·  {}",
                        if mx { "✓" } else { "—" },
                        if spf.trim().is_empty() { "brak" } else { &spf },
                        if dmarc.trim().is_empty() { "BRAK" } else { &dmarc },
                        if prov.is_empty() { "—" } else { &prov }
                    ),
                    if dmarc.trim().is_empty() { RED } else { MUTED },
                    false,
                ));
            }
            if !any {
                out.push(ln("  brak domen", DIM, false));
            }
        }
    }
    out.push(ln("", TEXT, false));
    out.push(ln(format!("▸ OSOBY ({})", p.osoby_n), ACCENT, true));
    if let Ok(mut st) =
        c.prepare("SELECT email, COALESCE(rola,'') FROM osoba WHERE podmiot_id=?1 ORDER BY email")
    {
        if let Ok(rows) = st.query_map(params![p.id], |r| Ok((qs(r, 0), qs(r, 1)))) {
            let mut any = false;
            for (email, rola) in rows.filter_map(|r| r.ok()) {
                any = true;
                out.push(ln(
                    if rola.is_empty() {
                        format!("  {email}")
                    } else {
                        format!("  {email}  ·  {rola}")
                    },
                    TEXT,
                    false,
                ));
            }
            if !any {
                out.push(ln("  brak kontaktów", DIM, false));
            }
        }
    }
    out.push(ln("", TEXT, false));
    out.push(ln("▸ INTERAKCJE (ostatnie 12)", ACCENT, true));
    if let Ok(mut st) = c.prepare(
        "SELECT ts, COALESCE(typ,''), COALESCE(email,''), COALESCE(temat,''), COALESCE(wynik,'-')
         FROM interakcja WHERE podmiot_id=?1 ORDER BY ts DESC, id DESC LIMIT 12",
    ) {
        if let Ok(rows) = st.query_map(params![p.id], |r| {
            Ok((qi(r, 0), qs(r, 1), qs(r, 2), qs(r, 3), qs(r, 4)))
        }) {
            let mut any = false;
            for (ts, typ, email, temat, wynik) in rows.filter_map(|r| r.ok()) {
                any = true;
                let col = match wynik.as_str() {
                    "odpowiedziano" => GREEN,
                    "optout" => RED,
                    "pilot" => ACCENT2,
                    _ => MUTED,
                };
                out.push(ln(
                    format!(
                        "  {}  {}  {}  — {} [{}]",
                        fmt_ts(ts),
                        typ,
                        email,
                        temat,
                        wynik
                    ),
                    col,
                    false,
                ));
            }
            if !any {
                out.push(ln("  brak interakcji", DIM, false));
            }
        }
    }
    out.push(ln("", TEXT, false));
    out.push(ln(format!("▸ SYGNAŁY ({})", sygnaly.len()), ACCENT, true));
    if sygnaly.is_empty() {
        out.push(ln("  brak sygnałów", DIM, false));
    } else {
        for (ts, typ, host, score, powody) in sygnaly {
            out.push(ln(
                format!(
                    "  {}  [{}]  host={}  score={}  {}",
                    fmt_ts(ts),
                    typ,
                    if host.is_empty() { "—" } else { &host },
                    score,
                    if powody.is_empty() { "—" } else { &powody }
                ),
                if score >= 65 { RED } else { ACCENT2 },
                false,
            ));
        }
    }
    out.push(ln("", TEXT, false));
    out.push(ln(format!("▸ NOTATKI ({})", notatki.len()), ACCENT, true));
    if notatki.is_empty() {
        out.push(ln("  brak notatek", DIM, false));
    } else {
        for (ts, autor, tresc) in notatki {
            out.push(ln(
                format!(
                    "  {}  {}  — {}",
                    fmt_ts(ts),
                    if autor.is_empty() { "—" } else { &autor },
                    tresc
                ),
                TEXT,
                false,
            ));
        }
    }
    out
}

fn domena_detail(o: &Ontology, data: &Data, d: &DomenaRow) -> Vec<Line> {
    let dm_ok = !d.dmarc.trim().is_empty();
    let spf_ok = !d.spf.trim().is_empty();
    let mut out = vec![
        ln(d.nazwa.as_str(), WHITE, true),
        ln(
            format!(
                "Podmiot: {} (#{})",
                if d.podmiot.is_empty() {
                    "—"
                } else {
                    &d.podmiot
                },
                d.podmiot_id
            ),
            TEXT,
            false,
        ),
        ln(
            format!(
                "MX: {}   ·   SPF: {}   ·   DMARC: {}   ·   provider: {}",
                if d.mx { "✓" } else { "BRAK" },
                if spf_ok { &d.spf } else { "brak" },
                if dm_ok { d.dmarc.as_str() } else { "BRAK" },
                if d.provider.is_empty() {
                    "—"
                } else {
                    &d.provider
                }
            ),
            if dm_ok { GREEN } else { RED },
            true,
        ),
        ln(
            format!("Ostatni audyt: {}", fmt_ts(d.audyt_ts)),
            MUTED,
            false,
        ),
        ln("", TEXT, false),
        ln("▸ WSKAŹNIKI INFRASTRUKTURY", ACCENT, true),
    ];
    let c = o.conn();
    if let Ok(mut st) =
        c.prepare("SELECT typ, wartosc FROM wskaznik WHERE domena_id=?1 ORDER BY typ, wartosc")
    {
        if let Ok(rows) = st.query_map(params![d.id], |r| Ok((qs(r, 0), qs(r, 1)))) {
            let mut any = false;
            for (typ, wartosc) in rows.filter_map(|r| r.ok()) {
                any = true;
                out.push(ln(format!("  {typ}: {wartosc}"), TEXT, false));
            }
            if !any {
                out.push(ln(
                    "  brak zapisanych wskaźników (uruchom recon-db)",
                    DIM,
                    false,
                ));
            }
        }
    }
    if let Some(p) = data.podmioty.iter().find(|p| p.id == d.podmiot_id) {
        out.push(ln("", TEXT, false));
        out.push(ln("▸ PODMIOT", ACCENT, true));
        out.push(ln(
            format!("  {} · {} pkt · {}", p.nazwa, p.score, p.tier()),
            tier_color(p.tier()),
            true,
        ));
        out.push(ln(
            format!(
                "  {} · {} · POP {}",
                if p.sektor.is_empty() {
                    "—"
                } else {
                    &p.sektor
                },
                if p.miasto.is_empty() {
                    "—"
                } else {
                    &p.miasto
                },
                fmt_num(p.pop)
            ),
            MUTED,
            false,
        ));
    }
    out
}

fn przetarg_detail(t: &PrzetargRow) -> Vec<Line> {
    let tier = tier_of(t.score);
    let col = tier_color(tier);
    let mut out = vec![
        ln(t.tytul.as_str(), WHITE, true),
        ln(
            format!("Dopasowanie: {} pkt  ·  {}", t.score, tier),
            col,
            true,
        ),
        ln(
            format!(
                "Organizator: {}",
                if t.org.is_empty() { "—" } else { &t.org }
            ),
            TEXT,
            false,
        ),
        ln(
            format!(
                "CPV: {}   ·   deadline: {}",
                if t.cpv.is_empty() { "—" } else { &t.cpv },
                if t.deadline.is_empty() {
                    "—"
                } else {
                    &t.deadline
                }
            ),
            TEXT,
            false,
        ),
        ln(
            format!(
                "Status: {}",
                if t.status.is_empty() {
                    "—"
                } else {
                    &t.status
                }
            ),
            TEXT,
            false,
        ),
        ln(format!("Dodano: {}", fmt_ts(t.created_ts)), MUTED, false),
    ];
    if !t.url.is_empty() {
        out.push(ln("", TEXT, false));
        out.push(ln(format!("URL: {}", t.url), ACCENT, false));
    }
    out
}

fn inter_detail(it: &InterRow) -> Vec<Line> {
    let col = match it.wynik.as_str() {
        "odpowiedziano" => GREEN,
        "optout" => RED,
        "pilot" => ACCENT2,
        _ => TEXT,
    };
    let mut out = vec![
        ln(
            format!("{}  ·  {}", fmt_ts(it.ts), fmt_ago(it.ts)),
            WHITE,
            true,
        ),
        ln(
            format!(
                "Typ: {}  ·  kierunek: {}  ·  wynik: {}",
                it.typ, it.kierunek, it.wynik
            ),
            col,
            true,
        ),
        ln(format!("Email: {}", it.email), TEXT, false),
        ln(
            format!(
                "Podmiot: {}",
                if it.podmiot.is_empty() {
                    "—"
                } else {
                    &it.podmiot
                }
            ),
            TEXT,
            false,
        ),
        ln(
            format!(
                "Temat: {}",
                if it.temat.is_empty() {
                    "—"
                } else {
                    &it.temat
                }
            ),
            TEXT,
            false,
        ),
    ];
    if !it.ref_id.is_empty() {
        out.push(ln(format!("Ref: {}", it.ref_id), MUTED, false));
    }
    out
}

fn help_modal() -> Modal {
    let lines = vec![
        ln("NAWIGACJA", ACCENT, true),
        ln("  1-7 · Tab / Shift+Tab    przełącz widok", TEXT, false),
        ln(
            "  ↑ ↓ / j k / PgUp PgDn     wybór i przewijanie listy",
            TEXT,
            false,
        ),
        ln(
            "  Home/End (g/G)            początek / koniec listy",
            TEXT,
            false,
        ),
        ln(
            "  Enter                      szczegóły zaznaczonego obiektu",
            TEXT,
            false,
        ),
        ln(
            "  /                          szukaj (filtruje bieżącą listę, Esc czyści)",
            TEXT,
            false,
        ),
        ln(
            "  :                          widok zapytań dQuery",
            TEXT,
            false,
        ),
        ln(
            "  i                          internet: wpisz frazę i Enter (DDG/Bing + DNS/WWW → baza)",
            TEXT,
            false,
        ),
        ln(
            "  person <imię nazwisko>     publiczne ślady osoby (web + lokalna baza → slad)",
            TEXT,
            false,
        ),
        ln(
            "  r                          odśwież dane z lokalnej bazy",
            TEXT,
            false,
        ),
        ln("  ?                          ta pomoc", TEXT, false),
        ln("  q / Ctrl+C                 wyjście", TEXT, false),
        ln("", TEXT, false),
        ln("FILTRY WIDOKÓW", ACCENT, true),
        ln(
            "  Podmioty:   t = tier (WSZYSTKIE → HOT → WARM → COLD), s = sort",
            TEXT,
            false,
        ),
        ln("              (SCORE → POP → NAZWA → MAILE)", TEXT, false),
        ln(
            "  Domeny:     d = filtr (WSZYSTKIE → BRAK DMARC → BRAK SPF → BRAK MX)",
            TEXT,
            false,
        ),
        ln("  Przetargi:  s = sort (SCORE → DEADLINE)", TEXT, false),
        ln(
            "  Interakcje: f = typ (WSZYSTKIE → email_sent → email_recv → notatka)",
            TEXT,
            false,
        ),
        ln(
            "  c           czyści filtry i wyszukiwanie w bieżącym widoku",
            TEXT,
            false,
        ),
        ln("", TEXT, false),
        ln("ZAPYTANIA (dQuery) — lokalna baza, zero LLM", ACCENT2, true),
        ln(
            "  podmioty[tier=HOT] domeny[dmarc=brak] limit 20",
            TEXT,
            false,
        ),
        ln("  domeny[dmarc=brak,spf=brak] limit 30", TEXT, false),
        ln("  przetargi[cpv=72*,status=nowy] limit 20", TEXT, false),
        ln(
            "  interakcje[typ=email_sent,since=7d] limit 50",
            TEXT,
            false,
        ),
        ln(
            "  Człony łączą się AND; prefiks ! lub - = negacja (bez powiązanego obiektu).",
            MUTED,
            false,
        ),
        ln("", TEXT, false),
        ln("DANE", ACCENT, true),
        ln(
            "  Wszystko czyta lokalny plik SQLite (SCRYER_DB, domyślnie",
            TEXT,
            false,
        ),
        ln(
            "  ~/.local/share/scryer/session.db). Import: scryer-core import <plik.json>.",
            TEXT,
            false,
        ),
        ln(
            "  Skróty: --dump wypisuje klatkę tekstową, --view wybiera widok, --size WxH.",
            MUTED,
            false,
        ),
    ];
    Modal {
        title: "POMOC · SCRYER TUI".into(),
        lines,
        scroll: 0,
    }
}

fn draw_hubs(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, g: &GraphData) {
    c.panel(
        x,
        y,
        w,
        h,
        &format!("HUBY INFRASTRUKTURY ({})", g.hubs.len()),
        ACCENT2,
    );
    let rows = (h - 2).max(0) as usize;
    if g.hubs.is_empty() {
        c.put(
            x + 2,
            y + 1,
            (w - 4).max(0) as usize,
            "Brak wspólnej infrastruktury (wymaga recon-db)",
            MUTED,
            PANEL,
            false,
        );
    }
    for (i, hb) in g.hubs.iter().take(rows).enumerate() {
        let ry = y + 1 + i as i32;
        let typ_col = match hb.typ.as_str() {
            "mx" => ACCENT,
            "ns" => ACCENT2,
            _ => AMBER,
        };
        c.put(x + 2, ry, 3, &hb.typ, typ_col, PANEL, true);
        let val_w = ((w - 12) / 3).clamp(8, 22) as usize;
        c.put(x + 6, ry, val_w, &hb.wartosc, WHITE, PANEL, false);
        let px = x + 6 + val_w as i32 + 1;
        let badge = format!(" {} pod. · {} dom. ", hb.podmioty_n, hb.domeny_n);
        c.put(px, ry, badge.chars().count(), &badge, AMBER, PANEL, false);
        let nx = px + badge.chars().count() as i32 + 1;
        if nx < x + w - 2 {
            c.put(
                nx,
                ry,
                (x + w - 2 - nx).max(0) as usize,
                &hb.nazwy,
                MUTED,
                PANEL,
                false,
            );
        }
    }
}

fn draw_bridges(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, g: &GraphData) {
    c.panel(
        x,
        y,
        w,
        h,
        &format!("MOSTY GRAFU ({})", g.bridges.len()),
        AMBER,
    );
    let rows = (h - 2).max(0) as usize;
    if g.bridges.is_empty() {
        c.put(
            x + 2,
            y + 1,
            (w - 4).max(0) as usize,
            "Brak mostów — graf spójny lub puste dane",
            GREEN,
            PANEL,
            false,
        );
    }
    for (i, b) in g.bridges.iter().take(rows).enumerate() {
        let ry = y + 1 + i as i32;
        c.put(x + 2, ry, 2, "⚠", AMBER, PANEL, false);
        c.put(x + 5, ry, (w - 7).max(0) as usize, b, TEXT, PANEL, false);
    }
}

// ------------------------------------------------------------------ pętla ---

fn parse_size(s: &str) -> Option<(usize, usize)> {
    let (a, b) = s.split_once('x')?;
    let w: usize = a.parse().ok()?;
    let h: usize = b.parse().ok()?;
    if w >= 40 && h >= 12 {
        Some((w, h))
    } else {
        None
    }
}

/// Tryb tekstowy: wypisz jedną klatkę bez ANSI (do testów, CI, podglądu).
pub fn dump(db: &Path, view: &str, size: &str) -> Result<String, String> {
    let onto = Ontology::open(db).map_err(|e| format!("otwarcie bazy {}: {e}", db.display()))?;
    onto.register_sql_functions();
    let mut app = App::new(&onto, db)?;
    if let Some(v) = View::from_name(view) {
        app.view = v;
    }
    let (w, h) = parse_size(size).unwrap_or((120, 40));
    let c = app.render(&onto, w, h);
    Ok(c.to_plain())
}

/// Uruchom interaktywny TUI na lokalnej bazie.
pub fn run(db: &Path) -> Result<(), String> {
    if !io::stdout().is_terminal() {
        return Err("TUI wymaga terminala. Podgląd tekstowy: scryer-core tui --dump".into());
    }
    let onto = Ontology::open(db).map_err(|e| format!("otwarcie bazy {}: {e}", db.display()))?;
    onto.register_sql_functions();
    let mut app = App::new(&onto, db)?;

    enable_raw_mode().map_err(|e| format!("raw mode: {e}"))?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, cursor::Hide).map_err(|e| e.to_string())?;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
        prev_hook(info);
    }));

    let res = event_loop(&mut app, &onto);
    let _ = disable_raw_mode();
    let _ = execute!(out, LeaveAlternateScreen, cursor::Show);
    let _ = writeln!(out, "\x1b[0m");
    res
}

fn event_loop(app: &mut App, onto: &Ontology) -> Result<(), String> {
    let mut out = io::stdout();
    let mut last_clock = app.clock.clone();
    let mut dirty = true;
    loop {
        if app.quit {
            break;
        }
        if dirty {
            let (tw, th) = size().unwrap_or((110, 32));
            let (w, h) = (tw.max(20) as usize, th.max(8) as usize);
            let c = app.render(onto, w, h);
            write!(out, "{}\x1b[1;1H", c.to_ansi()).map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            dirty = false;
        }
        if event::poll(Duration::from_millis(250)).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(onto, k);
                    dirty = true;
                }
                Event::Resize(_, _) => dirty = true,
                _ => {}
            }
        }
        let now = clock_now();
        if now != last_clock {
            last_clock = now.clone();
            app.clock = now;
            dirty = true;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ testy ---

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Ontology {
        let o = Ontology::open_memory().unwrap();
        o.import_leads_json(
            r#"{"leads":[
              {"org":"ZWiK Police","email":"kontakt@zwik-police.pl","sector":"wodociagi","pop":120000,"source":"t","city":"Police"},
              {"org":"Szpital Kraków","email":"biuro@szpital-krakow.pl","sector":"szpital","pop":50000,"source":"t","city":"Kraków"}
            ]}"#,
        )
        .unwrap();
        o.backfill_tier_scores();
        o.set_domena_mail("zwik-police.pl", Some("v=spf1 -all"), None);
        o.log_interakcja(&crate::ontology::NewInterakcja {
            typ: "email_sent".into(),
            kierunek: "out".into(),
            email: "kontakt@zwik-police.pl".into(),
            temat: "Audyt poczty".into(),
            ts: now_secs(),
            wynik: "-".into(),
            ref_id: "t1".into(),
        })
        .unwrap();
        o.upsert_przetarg(
            "Serwis wodociągów",
            "ZWiK Police",
            "https://example.invalid/t/1",
            "2027-01-15",
            "72.10.00",
            16,
        )
        .unwrap();
        o
    }

    #[test]
    fn dump_pulpitu_ma_kpi_i_leady() {
        let o = demo();
        let mut app = App::new(&o, Path::new(":memory:")).unwrap();
        let plain = app.render(&o, 120, 40).to_plain();
        assert!(plain.contains("SCRYER"));
        assert!(plain.contains("PODMIOTY"));
        assert!(plain.contains("TOP LEADY"));
        assert!(plain.contains("ZWiK Police"));
        assert!(plain.contains("ROZKŁAD TIERÓW"));
    }

    #[test]
    fn wszystkie_widoki_renderuja_sie_bez_paniki() {
        let o = demo();
        let mut app = App::new(&o, Path::new(":memory:")).unwrap();
        for v in View::ALL {
            app.view = v;
            let plain = app.render(&o, 100, 30).to_plain();
            assert!(!plain.is_empty(), "pusty widok {v:?}");
        }
        // wąski terminal też nie może wybuchnąć
        app.view = View::Podmioty;
        let _ = app.render(&o, 50, 16).to_plain();
    }

    #[test]
    fn fitry_i_sortowanie_podmiotow() {
        let o = demo();
        let mut app = App::new(&o, Path::new(":memory:")).unwrap();
        let all = app.podmioty_idx();
        assert_eq!(all.len(), 2);
        app.tier_filter = 1; // HOT
        let hot = app.podmioty_idx();
        assert!(hot.len() <= 1);
        app.tier_filter = 0;
        app.search = "krakow".into(); // fold: Kraków → krakow
        let found = app.podmioty_idx();
        assert_eq!(found.len(), 1);
        assert_eq!(app.data.podmioty[found[0]].nazwa, "Szpital Kraków");
    }

    #[test]
    fn klawisze_zmieniaja_widok_i_uruchamiaja_dquery() {
        let o = demo();
        let mut app = App::new(&o, Path::new(":memory:")).unwrap();
        let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(&o, key(KeyCode::Char('2')));
        assert_eq!(app.view, View::Podmioty);
        app.handle_key(&o, key(KeyCode::Down));
        // na wąskim terminalu modal szczegółów otwiera się Enterem
        app.handle_key(&o, key(KeyCode::Enter));
        assert!(app.modal.is_some());
        app.handle_key(&o, key(KeyCode::Esc));
        assert!(app.modal.is_none());
        app.handle_key(&o, key(KeyCode::Char(':')));
        assert_eq!(app.view, View::Zapytanie);
        for ch in "podmioty[sektor=wodociagi] limit 5".chars() {
            app.handle_key(&o, key(KeyCode::Char(ch)));
        }
        app.handle_key(&o, key(KeyCode::Enter));
        assert!(app.query_error.is_none(), "błąd: {:?}", app.query_error);
        assert_eq!(app.query_result.len(), 1);
        assert!(app.query_result[0].contains("ZWiK Police"));
        app.handle_key(&o, key(KeyCode::Char('q'))); // 'q' wpisuje się do pola, nie wychodzi
        assert!(!app.quit);
        app.handle_key(&o, KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.quit);
    }

    #[test]
    fn filtry_domen_i_graf() {
        let o = demo();
        let mut app = App::new(&o, Path::new(":memory:")).unwrap();
        let all = app.domeny_idx();
        assert_eq!(all.len(), 2);
        app.dom_filter = 1; // brak DMARC
        let brak = app.domeny_idx();
        assert_eq!(brak.len(), 2); // obie domeny bez DMARC
        app.dom_filter = 3; // brak MX
        assert!(app.domeny_idx().is_empty());
        let _ = app.render(&o, 120, 40).to_plain();
        app.view = View::Graf;
        let graf = app.render(&o, 120, 40).to_plain();
        assert!(graf.contains("HUBY INFRASTRUKTURY"));
    }
}
