//! Deterministic RFC 5545 iCalendar (`.ics`) exporter for French tax deadlines
//! (*échéancier fiscal* & litigation/procedure deadlines).

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::digest::Sha256Digest;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub summary: String,
    pub date: NaiveDate,
    pub description: String,
    pub category: String,
}

fn escape_ics_text(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('\r', "")
        .replace('\n', "\\n")
        .replace(';', "\\;")
        .replace(',', "\\,")
}

/// Fold a single RFC 5545 content line at 75 octets without splitting UTF-8 codepoints.
fn fold_ics_line(line: &str) -> String {
    if line.len() <= 75 {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut cur_bytes = 0usize;
    for ch in line.chars() {
        let clen = ch.len_utf8();
        if cur_bytes + clen > 75 && cur_bytes > 0 {
            out.push_str("\r\n ");
            cur_bytes = 1; // leading space octet
        }
        out.push(ch);
        cur_bytes += clen;
    }
    out
}

/// Render a deterministic RFC 5545 `VCALENDAR` payload from `events`.
pub fn render_ics_calendar(calendar_name: &str, events: &[CalendarEvent]) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        "PRODID:-//FrenchAdmin//Echeancier Fiscal//FR".to_owned(),
        "CALSCALE:GREGORIAN".to_owned(),
        "METHOD:PUBLISH".to_owned(),
        format!("X-WR-CALNAME:{}", escape_ics_text(calendar_name)),
    ];
    for ev in events {
        let uid_src = format!("{}|{}|{}", ev.date, ev.category, ev.summary);
        let uid = format!(
            "{}@frenchadmin.local",
            &Sha256Digest::of_bytes(uid_src.as_bytes()).to_hex()[..16]
        );
        let dt = ev.date.format("%Y%m%d").to_string();
        lines.push("BEGIN:VEVENT".to_owned());
        lines.push(format!("UID:{uid}"));
        lines.push(format!("DTSTAMP:{dt}T080000Z"));
        lines.push(format!("DTSTART;VALUE=DATE:{dt}"));
        lines.push(format!("SUMMARY:{}", escape_ics_text(&ev.summary)));
        lines.push(format!("DESCRIPTION:{}", escape_ics_text(&ev.description)));
        lines.push(format!("CATEGORIES:{}", escape_ics_text(&ev.category)));
        lines.push("END:VEVENT".to_owned());
    }
    lines.push("END:VCALENDAR".to_owned());
    lines
        .into_iter()
        .map(|l| fold_ics_line(&l))
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_deterministic_rfc5545_folded_calendar() {
        let ev = CalendarEvent {
            summary: "Déclaration TVA CA12; échéance annuelle".to_owned(),
            date: NaiveDate::from_ymd_opt(2026, 5, 4).unwrap(),
            description: "Régime réel simplifié — CGI art. 287\nVérifier les acomptes de juillet et décembre pour éviter les majorations.".to_owned(),
            category: "TVA".to_owned(),
        };
        let a = render_ics_calendar("Échéancier Fiscal", std::slice::from_ref(&ev));
        let b = render_ics_calendar("Échéancier Fiscal", &[ev]);
        assert_eq!(a, b);
        assert!(a.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(a.contains("UID:"));
        assert!(a.contains("DTSTART;VALUE=DATE:20260504\r\n"));
        assert!(a.contains("\\;"));
        for line in a.split("\r\n") {
            assert!(line.len() <= 75, "line exceeds 75 bytes: {line}");
        }
    }
}
