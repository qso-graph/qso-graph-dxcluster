// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    astro::Station,
    beacons,
    model::{
        CHART_BANDS, Editor, Model, SILENCE_TIMEOUT_DETAIL, Spot, SpotsView, Status, clip,
        frequency, frequency_text, sanitize,
    },
    theme::{Appearance, Role},
};
use qso_graph_dxcluster::Value;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::{Frame, layout::Rect, widgets::Paragraph};
use std::time::Duration;

mod ribbon;
pub(super) mod space_weather;
mod weather_history;

pub fn field(frame: &mut Frame<'_>, rect: Rect, text: &str, marker: bool) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let text = clip(&sanitize(text), rect.width as usize, marker);
    frame.render_widget(Paragraph::new(text), rect);
}
fn line(frame: &mut Frame<'_>, area: Rect, y: u16, text: &str) {
    field(frame, Rect::new(area.x, y, area.width, 1), text, false);
}
/// Returns whether this frame drew the solar flux chart (QGDXC-TUI-0123).
pub fn draw(frame: &mut Frame<'_>, model: &Model, now: Duration) -> bool {
    let area = frame.area();
    if area.width < 80 || area.height < 24 {
        if area.height > 0 {
            line(
                frame,
                area,
                area.y,
                "Enlarge window to at least 80 columns and 24 rows. q: quit",
            );
        }
        return false;
    }
    for cell in &mut frame.buffer_mut().content {
        cell.set_style(model.appearance.style(Role::Text));
    }
    match &model.editor {
        Editor::Limits {
            values,
            cursor,
            error,
        } => {
            line(
                frame,
                area,
                0,
                "Limits: Enter commits, Esc cancels, Ctrl-C quits",
            );
            line(
                frame,
                area,
                1,
                "Up/Down/Tab moves; digits and Backspace edit",
            );
            for (index, label) in ["Human", "Skimmer"].iter().enumerate() {
                line(
                    frame,
                    area,
                    3 + index as u16,
                    &format!(
                        "{} {label}: {}",
                        if index == *cursor { ">" } else { " " },
                        values[index]
                    ),
                );
            }
            line(frame, area, area.height - 2, error);
            return false;
        }
        Editor::Calls { text, error, .. } => {
            line(
                frame,
                area,
                0,
                "Callsign filter: Enter commits, Esc cancels, Ctrl-C quits",
            );
            let safe = sanitize(text);
            let rows = area.height as usize - 5;
            let capacity = rows * area.width as usize;
            let start = safe.len().saturating_sub(capacity);
            for (index, chunk) in safe.as_bytes()[start..]
                .chunks(area.width as usize)
                .enumerate()
            {
                // Sanitization guarantees ASCII, including for hostile pastes.
                let text = std::str::from_utf8(chunk).expect("sanitized ASCII");
                line(frame, area, index as u16 + 2, text);
            }
            line(frame, area, area.height - 2, error);
            return false;
        }
        Editor::Select {
            band,
            cursor,
            selected,
        } => {
            line(
                frame,
                area,
                0,
                if *band {
                    "Band filter: Up/Down, Space toggles, Enter commits, Esc cancels"
                } else {
                    "Mode filter: Up/Down, Space toggles, Enter commits, Esc cancels"
                },
            );
            let options = Model::selections(*band);
            let all = match selected.len() {
                0 => " ",
                n if n == options.len() => "x",
                _ => "-",
            };
            let rows = area.height as usize - 2;
            let start = cursor.saturating_sub(rows - 1);
            let entries = std::iter::once(("All", all)).chain(
                options
                    .iter()
                    .map(|v| (v.as_str(), if selected.contains(v) { "x" } else { " " })),
            );
            for (index, (value, mark)) in entries.enumerate().skip(start).take(rows) {
                line(
                    frame,
                    area,
                    (index - start + 2) as u16,
                    &format!(
                        "{} [{mark}] {value}",
                        if index == *cursor { ">" } else { " " },
                    ),
                );
            }
            return false;
        }
        Editor::Help => {
            for (y, text) in [
                "QG DX Cluster: receive-only multi-source spot viewer",
                "q / Ctrl-C: quit   b: bands   m: modes   /: callsign patterns",
                "k: all/human/skimmer   s: hide self-spots   1-8: hide/show source   c: clear",
                "p: pause/resume scrolling (reception continues)   t: theme   M: map   B: beacons   d: dupes",
                "Up/Down/PageUp/PageDown/Home: scroll   l limits   ?: help",
                "Callsign editor: printable keys are data; Backspace deletes",
                "Enter commits; Escape cancels. Wildcards: * any run, ? one character",
                "Band/mode: Up/Down moves, Space toggles (All: every value), Enter, Esc cancels",
                "Limits: Up/Down/Tab moves, digits/Backspace edit, Enter commits, Esc cancels",
                "Esc / Enter / ?: return   Ctrl-C quits from every screen",
            ]
            .iter()
            .enumerate()
            {
                line(frame, area, y as u16, text);
            }
            for (i, source) in model.sources.iter().enumerate() {
                line(frame, area, 10 + i as u16, &source.line(now));
            }
            line(frame, area, 18, "W: space weather");
            line(frame, area, 19, &model.summary());
            return false;
        }
        Editor::Normal => {}
    }
    dashboard(frame, model, now)
}

const SUP: [&str; 8] = ["¹", "²", "³", "⁴", "⁵", "⁶", "⁷", "⁸"];
const BLOCK: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const BAND_CHART_ROWS: u16 = 5;
const BAND_ROLES: [Role; 11] = [
    Role::B160,
    Role::B80,
    Role::B60,
    Role::B40,
    Role::B30,
    Role::B20,
    Role::B17,
    Role::B15,
    Role::B12,
    Role::B10,
    Role::B6,
];

// Only this writer accepts trusted UI glyphs. All external values use safe().
struct Row<'a, 'b> {
    frame: &'a mut Frame<'b>,
    x: u16,
    y: u16,
    end: u16,
}
impl<'a, 'b> Row<'a, 'b> {
    fn new(frame: &'a mut Frame<'b>, x: u16, y: u16, width: u16) -> Self {
        Self {
            frame,
            x,
            y,
            end: x.saturating_add(width),
        }
    }
    fn ui(&mut self, text: &str, style: Style) {
        for ch in text.chars() {
            if self.x >= self.end {
                break;
            }
            if let Some(cell) = self.frame.buffer_mut().cell_mut((self.x, self.y)) {
                cell.set_char(ch).set_style(style);
            }
            self.x += 1;
        }
    }
    fn safe(&mut self, text: &str, width: usize, right: bool, style: Style, marker: bool) {
        let value = clip(&sanitize(text), width, marker);
        let value = if right {
            format!("{value:>width$}")
        } else {
            format!("{value:<width$}")
        };
        self.ui(&value, style);
    }
}
fn put(frame: &mut Frame<'_>, x: u16, y: u16, width: u16, text: &str, style: Style) {
    Row::new(frame, x, y, width).ui(text, style);
}
fn border(
    frame: &mut Frame<'_>,
    position: (u16, u16, u16),
    top: bool,
    left: &str,
    right: &str,
    a: Appearance,
) {
    let (x, y, width) = position;
    let (l, r) = if top { ("╭", "╮") } else { ("╰", "╯") };
    put(
        frame,
        x,
        y,
        width,
        &format!("{l}{}{r}", "─".repeat(width.saturating_sub(2) as usize)),
        a.style(Role::Border),
    );
    put(
        frame,
        x + 2,
        y,
        width.saturating_sub(4),
        left,
        a.style(Role::Title).add_modifier(Modifier::BOLD),
    );
    let len = right.chars().count().min(width.saturating_sub(4) as usize) as u16;
    put(
        frame,
        x + width - 2 - len,
        y,
        len,
        right,
        a.style(Role::Dim),
    );
}
fn sides(frame: &mut Frame<'_>, x: u16, y: u16, width: u16, a: Appearance) {
    put(frame, x, y, 1, "│", a.style(Role::Border));
    put(frame, x + width - 1, y, 1, "│", a.style(Role::Border));
}
fn panel_rows(sources: usize) -> u16 {
    (sources as u16 * 2).max(BAND_CHART_ROWS)
}
pub fn list_rows(width: u16, height: u16, model: &Model, now: Duration) -> u16 {
    height.saturating_sub(if width >= 100 {
        panel_rows(model.sources.len()) + 7
    } else {
        6 + compact_details(model, now).count() as u16
    })
}
fn band_role(band: &str) -> Role {
    CHART_BANDS
        .iter()
        .position(|b| *b == band)
        .map_or(Role::Text, |i| BAND_ROLES[i])
}
fn mode_role(mode: &str) -> Role {
    match mode {
        "CW" => Role::Cw,
        "FT8" => Role::Ft8,
        "SSB" => Role::Ssb,
        "RTTY" => Role::Rtty,
        _ => Role::Text,
    }
}
fn integer(spot: &Spot, field: &str) -> Option<i64> {
    match spot.event.fields.get(field) {
        Some(Value::Integer(v)) => Some(*v),
        _ => None,
    }
}
fn snr_role(snr: Option<i64>) -> Role {
    match snr {
        Some(20..) => Role::Good,
        Some(8..) => Role::Text,
        _ => Role::Dim,
    }
}
fn spark(row: &mut Row<'_, '_>, values: &[u64], a: Appearance, hidden: bool) {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    for v in values {
        let ch = if *v == 0 {
            '▁'
        } else {
            BLOCK[1 + (u128::from(*v) * 7 / u128::from(max)) as usize]
        };
        row.ui(
            &ch.to_string(),
            a.style(if *v == 0 || hidden {
                Role::Dim
            } else {
                Role::Spark
            }),
        );
    }
}
fn history(model: &Model, now: Duration, source: Option<usize>, n: usize) -> Vec<u64> {
    let mut bins = vec![0; n];
    let minute = now.as_secs() / 60;
    for b in &model.activity {
        let age = minute.saturating_sub(b.second / 60) as usize;
        if age < n {
            bins[n - 1 - age] += source.map_or_else(|| b.sources.iter().sum(), |i| b.sources[i]);
        }
    }
    bins
}
fn state(source: &Status, now: Duration) -> (char, Role, String) {
    if source.hidden {
        return ('○', Role::Dim, "off".into());
    }
    if !source.diagnostic.is_empty() {
        return ('○', Role::Bad, "error".into());
    }
    if let Some(at) = source.retry_deadline(now) {
        return (
            '◐',
            Role::Warning,
            format!(
                "retry {}s",
                at.saturating_sub(now).as_millis().div_ceil(1000)
            ),
        );
    }
    if let Some(minutes) = source.quiet_minutes(now) {
        return ('◐', Role::Warning, format!("quiet {minutes}m"));
    }
    match source.state.as_str() {
        "ready" => ('●', Role::Good, "ready".into()),
        "connecting" | "await_login" | "await_identity" | "setup" | "negotiating"
        | "authenticating" | "backoff" | "retrying" => ('◐', Role::Warning, source.state.clone()),
        _ => ('○', Role::Bad, source.state.clone()),
    }
}
fn source_detail(source: &Status, now: Duration) -> Option<String> {
    if !source.diagnostic.is_empty() {
        return Some(format!("error: {}", source.diagnostic));
    }
    if source.complete {
        return Some("replay finished".into());
    }
    let skipped = source.pota_skipped.filter(|&n| n != 0);
    let message = if let Some(at) = source.retry_deadline(now) {
        format!(
            "retrying in {}s",
            at.saturating_sub(now).as_millis().div_ceil(1000)
        )
    } else {
        match source.state.as_str() {
            "ready" => {
                return source
                    .quiet_detail(now)
                    .or_else(|| skipped.map(|n| format!("skipped: {n}")));
            }
            "failed" if source.server == "pota" => "request failed",
            "" | "connecting" => "connecting",
            "await_login" => "waiting for login",
            "await_identity" => "waiting for identification",
            "setup" => "completing setup",
            "negotiating" => "negotiating connection",
            "authenticating" => "authenticating",
            "backoff" | "retrying" => "retrying",
            "blocked" => "connection failed",
            "disconnected" => "disconnected",
            _ => "connection pending",
        }
        .into()
    };
    let reason = match source.reason.as_str() {
        "retry_scheduled" if source.silence_timeout => SILENCE_TIMEOUT_DETAIL.into(),
        "" | "retry_scheduled" | "connected" => String::new(),
        "eof" => "connection closed".into(),
        "retry_exhausted" => "retries exhausted".into(),
        "silence_timeout" => SILENCE_TIMEOUT_DETAIL.into(),
        other => other.replace('_', " "),
    };
    let mut detail = if reason.is_empty() || message == reason {
        message
    } else {
        format!("{message}: {reason}")
    };
    if let Some(n) = skipped {
        detail.push_str(&format!(", skipped: {n}"));
    }
    if source.silence_timeout && source.reason == "retry_exhausted" {
        detail.push_str(&format!(", {SILENCE_TIMEOUT_DETAIL}"));
    }
    Some(detail)
}
fn compact_details(model: &Model, now: Duration) -> impl Iterator<Item = (usize, &Status)> {
    model
        .sources
        .iter()
        .enumerate()
        .filter(move |(_, source)| source.silence_timeout || source.quiet_minutes(now).is_some())
}
fn source_detail_row(
    frame: &mut Frame<'_>,
    y: u16,
    width: u16,
    index: usize,
    detail: &str,
    a: Appearance,
) {
    let mut row = Row::new(frame, 2, y, width - 3);
    row.ui(SUP[index], a.style(Role::Dim));
    row.ui(" ", a.style(Role::Dim));
    row.safe(
        detail,
        (width - 6) as usize,
        false,
        a.style(Role::Dim),
        false,
    );
}
fn comma(value: u64) -> String {
    let text = value.to_string();
    text.chars()
        .enumerate()
        .fold(String::new(), |mut out, (i, c)| {
            if i > 0 && (text.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
            out
        })
}
pub(super) fn source_count(count: u64) -> String {
    // QGDXC-TUI-0055: switch units when the next whole-unit value needs seven cells.
    match count {
        0..=99_999 => comma(count),
        100_000..=999_999 => format!("{}k", count / 1_000),
        1_000_000..=9_999_999 => format!("{}.{}M", count / 1_000_000, count / 100_000 % 10),
        10_000_000..=99_999_999_999 => format!("{}M", count / 1_000_000),
        100_000_000_000..=99_999_999_999_999 => format!("{}G", count / 1_000_000_000),
        100_000_000_000_000..=99_999_999_999_999_999 => format!("{}T", count / 1_000_000_000_000),
        _ => format!("{}P", count / 1_000_000_000_000_000),
    }
}
// Gregorian conversion from days since the Unix epoch; UTC uses no local zone.
pub(super) fn utc_parts(seconds: u64) -> (i64, i64, i64) {
    let days = (seconds / 86400) as i64 + 719468;
    let era = days / 146097;
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}
fn utc(seconds: u64) -> String {
    let (year, month, day) = utc_parts(seconds);
    format!(
        "{year:04}-{month:02}-{day:02}  {:02}:{:02}:{:02}Z",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}
// The supplied border width excludes the corners and their adjacent cells.
pub(super) fn station_border(frame: &mut Frame<'_>, area: Rect, station: &Station, a: Appearance) {
    let room = usize::from(area.width);
    let sun_width = " Sun UTC ".len() + station.sun.chars().count();
    if sun_width > room {
        return;
    }
    let mut row = Row::new(frame, area.x, area.y, area.width);
    let heading = a.style(Role::Heading);
    let text = a.style(Role::Text);
    row.ui(" Sun", heading);
    row.ui(&station.sun, text);
    if sun_width + " · Moon".chars().count() + station.moon.chars().count() <= room {
        row.ui(" · ", text);
        row.ui("Moon", heading);
        row.ui(&station.moon, text);
    }
    row.ui(" UTC ", heading);
}

fn dashboard(frame: &mut Frame<'_>, m: &Model, now: Duration) -> bool {
    let area = frame.area();
    let w = area.width;
    let wide = w >= 100;
    let a = m.appearance;
    // Set foreground only. Every unused cell retains the terminal background.
    let utc_now = m.utc_seconds(now);
    let date = utc(utc_now);
    let ribbon = ribbon::Ribbon::current(m, utc_now);
    let date_width = if wide { 21 } else { 21.min(w / 3) };
    let mut row = Row::new(frame, 0, 0, w - date_width - 1);
    row.ui(" QG DX Cluster ", a.chip(true));
    // QGDXC-TUI-0070: the running version, beside the logo.
    row.ui(concat!(" v", env!("CARGO_PKG_VERSION")), a.style(Role::Dim));
    let live = m.sources.iter().filter(|s| s.state == "ready").count();
    row.ui(
        &format!(
            "  {live} {} live",
            if live == 1 { "source" } else { "sources" }
        ),
        a.style(Role::Text),
    );
    if wide {
        row.ui("  ·  ", a.style(Role::Dim));
        row.ui(
            &format!("{} spots", comma(m.spots.len() as u64)),
            a.style(Role::Text),
        );
    }
    row.ui("  ·  ", a.style(Role::Dim));
    let rate: u64 = m
        .activity
        .iter()
        .filter(|b| now.as_secs().saturating_sub(b.second) < 60)
        .map(|b| b.sources.iter().sum::<u64>())
        .sum();
    // Compact: the version needs the room; the sparkline still shows the rate.
    if wide {
        row.ui(&format!("{rate}/min "), a.style(Role::Text));
    }
    spark(&mut row, &history(m, now, None, 12), a, false);
    put(
        frame,
        w - date_width - 1,
        0,
        date_width,
        &date,
        a.style(Role::Title).add_modifier(Modifier::BOLD),
    );
    let title_y = if wide {
        let lw = w / 2;
        let rw = w - lw;
        let rows = panel_rows(m.sources.len());
        let details: Vec<_> = m
            .sources
            .iter()
            .enumerate()
            .filter_map(|(i, source)| source_detail(source, now).map(|text| (i, text)))
            .collect();
        border(frame, (0, 1, lw), true, " sources ", " 1-8 toggles ", a);
        ribbon::panel_top(
            frame,
            (lw, 1, rw),
            (" bands ", " last 15 min "),
            a,
            ribbon.as_ref().filter(|_| rows == BAND_CHART_ROWS),
        );
        let mut counts = [0; 11];
        for b in m
            .activity
            .iter()
            .filter(|b| now.as_secs().saturating_sub(b.second) < 900)
        {
            for (i, n) in b.bands.iter().enumerate() {
                counts[i] += n;
            }
        }
        let max = counts.iter().copied().max().unwrap_or(0).max(1);
        for r in 0..rows {
            let y = 2 + r;
            sides(frame, 0, y, lw, a);
            sides(frame, lw, y, rw, a);
            if r < m.sources.len() as u16 {
                let i = r as usize;
                let source = &m.sources[i];
                let (dot, role, state) = state(source, now);
                let text = if source.hidden { Role::Dim } else { Role::Text };
                let mut row = Row::new(frame, 1, y, lw - 2);
                row.ui(&format!(" {} ", SUP[i]), a.style(Role::Accent));
                row.ui(&dot.to_string(), a.style(role));
                row.ui(" ", a.style(Role::Text));
                // Shrink the host on narrower wide screens, keeping activity visible.
                row.safe(
                    &source.label,
                    (lw.saturating_sub(44)).max(6) as usize,
                    false,
                    a.style(text),
                    true,
                );
                row.ui(" ", a.style(Role::Text));
                let profile = match source.server.as_str() {
                    "dxspider" => "DXSpider",
                    "rbn" => "RBN",
                    "arcluster" => "AR-Cluster",
                    "cccluster" => "CC Cluster",
                    other => other,
                };
                row.safe(profile, 11, false, a.style(Role::Dim), true);
                row.safe(&state, 9, false, a.style(role), true);
                row.safe(&source_count(source.count), 6, true, a.style(text), true);
                row.ui("  ", a.style(Role::Text));
                spark(&mut row, &history(m, now, Some(i), 8), a, source.hidden);
            } else if let Some((i, detail)) = details.get(r as usize - m.sources.len()) {
                source_detail_row(frame, y, lw, *i, detail, a);
            }
            if r < BAND_CHART_ROWS {
                let cell = (rw - 3) / 11;
                for i in 0..11 {
                    let text = if r < 3 {
                        let level = (u128::from(counts[i]) * 24).div_ceil(u128::from(max)) as u16;
                        let v = level.saturating_sub((2 - r) * 8).min(8);
                        let ch = if r == 2 && counts[i] > 0 && v == 0 {
                            '▁'
                        } else {
                            BLOCK[v as usize]
                        };
                        format!(
                            " {} ",
                            ch.to_string().repeat(cell.saturating_sub(2) as usize)
                        )
                    } else if r == 3 {
                        format!(
                            "{:^width$}",
                            CHART_BANDS[i].trim_end_matches('m'),
                            width = cell as usize
                        )
                    } else {
                        format!("{:^width$}", counts[i], width = cell as usize)
                    };
                    put(
                        frame,
                        lw + 2 + i as u16 * cell,
                        y,
                        cell,
                        &text,
                        a.style(if r == 4 { Role::Dim } else { BAND_ROLES[i] }),
                    );
                }
            }
        }
        if rows > BAND_CHART_ROWS
            && let Some(ribbon) = &ribbon
        {
            ribbon.draw(frame, (lw + 2, 2 + BAND_CHART_ROWS, rw - 4), a);
        }
        border(frame, (0, rows + 2, lw), false, "", "", a);
        if m.astro.place().is_some()
            && let Some(figures) = m.astro.at(utc_now).as_ref()
            && let Some(station) = &figures.station
        {
            station_border(frame, Rect::new(2, rows + 2, lw - 4, 1), station, a);
        }
        border(frame, (lw, rows + 2, rw), false, "", "", a);
        if let Some(solar) = &m.solar {
            let room = rw.saturating_sub(4);
            let parts = solar_parts(solar, now, true, room as usize);
            let mut row = Row::new(frame, lw + 2, rows + 2, room);
            for (text, role) in &parts {
                row.ui(text, a.style(*role));
            }
        }
        rows + 3
    } else {
        let mut row = Row::new(frame, 1, 1, w - 2);
        let width = ((w - 2) as usize / m.sources.len().max(1)).saturating_sub(3);
        for (i, source) in m.sources.iter().enumerate() {
            let (dot, role, state) = state(source, now);
            row.ui(SUP[i], a.style(Role::Accent));
            row.ui(&dot.to_string(), a.style(role));
            row.ui(" ", a.style(Role::Text));
            let name = source.label.split('.').next().unwrap_or(&source.label);
            let text = a.style(Role::Text);
            if state == "ready" || state.starts_with("quiet ") {
                let (summary, style) = if state == "ready" {
                    (source_count(source.count), text)
                } else {
                    (state, a.style(role))
                };
                // Reserve space for the summary before clipping the label.
                let label_width = name.len().min(width.saturating_sub(summary.len() + 1));
                let mut room = width;
                if label_width > 0 {
                    row.safe(name, label_width, false, text, true);
                    row.ui(" ", text);
                    room -= label_width + 1;
                }
                row.safe(&summary, room, false, style, true);
            } else {
                let suffix = if source.complete { " COMPLETE" } else { "" };
                row.safe(
                    &format!("{name} {state}{suffix}"),
                    width - 1,
                    false,
                    text,
                    true,
                );
                row.ui(" ", text);
            }
        }
        let mut y = 2;
        for (i, source) in compact_details(m, now) {
            if let Some(detail) = source_detail(source, now) {
                source_detail_row(frame, y, w, i, &detail, a);
                y += 1;
            }
        }
        y
    };
    let hidden = m.sources.iter().filter(|s| s.hidden).count();
    let summary = m.filters.summary();
    let active = hidden > 0 || summary != "Filters: off";
    let filters = if !active {
        " filter all bands · all modes · all kinds ".into()
    } else {
        format!(
            " filter {}{} ",
            summary.strip_prefix("Filters: ").unwrap_or(&summary),
            if hidden > 0 {
                format!(" hidden:{hidden}")
            } else {
                String::new()
            }
        )
    };
    let bounds = (title_y, area.height - 2);
    let compact_ribbon = ribbon.as_ref().filter(|_| !wide);
    let mut flux_chart_drawn = false;
    match m.spots_view {
        SpotsView::Weather => {
            flux_chart_drawn = space_weather::draw(frame, bounds, m, now, compact_ribbon);
        }
        SpotsView::Beacons => beacon_view(
            frame,
            bounds,
            m,
            now,
            " SNR dB · last 15 min · all sources ",
            compact_ribbon,
        ),
        SpotsView::Map => spot_map(
            frame,
            bounds,
            m,
            now,
            &right_filters(m, &filters),
            compact_ribbon,
        ),
        SpotsView::List => {}
    }
    if m.spots_view != SpotsView::List {
        footer(frame, area.height - 1, w, m);
        return flux_chart_drawn;
    }
    let left = " spots newest first ";
    let right = if m.paused {
        format!(" PAUSED · {} new ", m.paused_new())
    } else {
        filters.clone()
    };
    ribbon::panel_top(frame, (0, title_y, w), (left, &right), a, compact_ribbon);
    put(
        frame,
        9,
        title_y,
        12,
        "newest first",
        a.style(Role::Dim).remove_modifier(Modifier::BOLD),
    );
    if m.paused {
        let len = right.chars().count() as u16;
        put(frame, w - len - 2, title_y, len, &right, a.chip(false));
    }
    let bottom = area.height - 2;
    for y in title_y + 1..bottom {
        sides(frame, 0, y, w, a);
    }
    spot_header(frame, title_y + 1, w, wide, a, source_width(m));
    let matching = m.matching();
    for (i, spot) in matching
        .iter()
        .skip(m.offset(&matching))
        .take(bottom.saturating_sub(title_y + 2 + u16::from(m.paused && active)) as usize)
        .enumerate()
    {
        spot_row(frame, title_y + 2 + i as u16, w, wide, spot, m, now);
    }
    if m.paused && active {
        let mut row = Row::new(frame, 1, bottom - 1, w - 2);
        row.safe(
            &filters,
            (w - 2) as usize,
            false,
            a.style(Role::Text),
            false,
        );
    }
    border(
        frame,
        (0, bottom, w),
        false,
        &format!(" {} received ", comma(m.total)),
        &format!(
            " {} human · {} skimmer ",
            comma(m.kept_human as u64),
            comma(m.kept_skimmer as u64)
        ),
        a,
    );
    if !wide && let Some(solar) = &m.solar {
        // QGDXC-TUI-0091: centered between the two labels, only when it fits.
        let parts = solar_parts(solar, now, false, usize::MAX);
        let len: u16 = parts.iter().map(|(t, _)| t.chars().count() as u16).sum();
        // Each label's extent as `border` places it; one border cell must remain on each side.
        let left_end = 2 + format!(" {} received ", comma(m.total)).chars().count() as u16;
        let right_start = w.saturating_sub(
            2 + format!(
                " {} human · {} skimmer ",
                comma(m.kept_human as u64),
                comma(m.kept_skimmer as u64)
            )
            .chars()
            .count() as u16,
        );
        let x = w.saturating_sub(len) / 2;
        if x > left_end && x + len < right_start {
            let mut row = Row::new(frame, x, bottom, len);
            for (text, role) in &parts {
                row.ui(text, a.style(*role));
            }
        }
    }
    footer(frame, area.height - 1, w, m);
    false
}
/// QGDXC-TUI-0091 and QGDXC-TUI-0092: the kept WWV or WCY figures, with their roles.
/// In the wide layout the text is fitted to `room` cells: first everything with the hour as
/// `hh:00 UTC`, then without expK and R, then with the hour as `hhZ`.
fn solar_parts(
    solar: &super::model::Solar,
    now: Duration,
    wide: bool,
    room: usize,
) -> Vec<(String, Role)> {
    let build = |utc: bool, extras: bool| {
        let stale = solar.stale(now);
        let role = |r: Role| if stale { Role::Dim } else { r };
        let k_role = |k: i64| match k {
            4 => Role::Warning,
            5..=9 => Role::Bad,
            _ => Role::Text,
        };
        let mut fields = vec![("SFI", solar.sfi, Role::Text), ("A", solar.a, Role::Text)];
        fields.push(("K", solar.k, solar.k.map_or(Role::Text, k_role)));
        if wide && extras {
            fields.push(("expK", solar.expected_k, Role::Text));
            fields.push(("R", solar.r, Role::Text));
        }
        let mut parts: Vec<(String, Role)> = vec![];
        if wide {
            let hour = solar
                .hour
                .map(|h| {
                    if utc {
                        format!(" {h:02}:00 UTC")
                    } else {
                        format!(" {h:02}Z")
                    }
                })
                .unwrap_or_default();
            parts.push((SUP[solar.source.min(7)].to_string(), role(Role::Accent)));
            parts.push((
                format!("{}{hour}", if solar.wcy { "WCY" } else { "WWV" }),
                role(Role::Title),
            ));
        }
        let sep = if wide { " · " } else { " " };
        for (name, value, r) in fields {
            let Some(value) = value else { continue };
            if !parts.is_empty() {
                parts.push((sep.into(), role(Role::Dim)));
            }
            parts.push((format!("{name} "), role(Role::Dim)));
            parts.push((value.to_string(), role(r)));
        }
        if wide && stale {
            parts.push((" · stale".into(), Role::Dim));
        }
        if !parts.is_empty() {
            parts.insert(0, (" ".into(), Role::Dim));
            parts.push((" ".into(), Role::Dim));
        }
        parts
    };
    if !wide {
        return build(false, false);
    }
    let width = |p: &Vec<(String, Role)>| p.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    [(true, true), (true, false), (false, false)]
        .into_iter()
        .map(|(utc, extras)| build(utc, extras))
        .find(|p| width(p) <= room)
        .unwrap_or_else(|| build(false, false))
}
fn right_filters(m: &Model, filters: &str) -> String {
    if m.paused {
        format!(" PAUSED · {} new ", m.paused_new())
    } else {
        filters.to_owned()
    }
}
/// How long a path stays on the map, by spot kind (QGDXC-TUI-0085).
pub const HUMAN_PATH: Duration = Duration::from_secs(60);
pub const SKIMMER_PATH: Duration = Duration::from_secs(20);
/// Most paths drawn in one frame, newest first (QGDXC-TUI-0086).
pub const MAX_PATHS: usize = 200;
/// The spots that have a path on the map now, newest first, with each path's role.
pub(crate) fn map_paths(m: &Model, now: Duration) -> Vec<(&Spot, Role)> {
    m.matching()
        .into_iter()
        .filter(|s| s.ends.is_some())
        .filter_map(|s| {
            let age = now.saturating_sub(s.born);
            let human = s.event.get("spot_kind") == Some("human");
            let role = if !human {
                (age < SKIMMER_PATH).then_some(Role::Dim)
            } else if age < HUMAN_PATH / 3 {
                Some(band_role(s.band))
            } else if age < HUMAN_PATH * 2 / 3 {
                Some(Role::Dim)
            } else if age < HUMAN_PATH {
                Some(Role::Border)
            } else {
                None
            };
            role.map(|r| (s, r))
        })
        .take(MAX_PATHS)
        .collect()
}
fn spot_map(
    frame: &mut Frame<'_>,
    (top, bottom): (u16, u16),
    m: &Model,
    now: Duration,
    right: &str,
    ribbon: Option<&ribbon::Ribbon<'_>>,
) {
    use ratatui::symbols::Marker;
    use ratatui::widgets::canvas::{Canvas, Circle, Line, Map, MapResolution, Points};
    let a = m.appearance;
    let w = frame.area().width;
    let paths = map_paths(m, now);
    ribbon::panel_top(frame, (0, top, w), (" map ", right), a, ribbon);
    for y in top + 1..bottom {
        sides(frame, 0, y, w, a);
    }
    let count = format!(" {} paths · M list ", paths.len());
    let mut legend = " grid ● · prefix ○ · beacon ◆ · sun * · moon o ".to_owned();
    if m.astro.place().is_some() {
        legend.push_str("· you + ");
    }
    let legend_room = (w as usize).saturating_sub(4 + count.chars().count());
    let legend: String = legend.chars().take(legend_room).collect();
    border(frame, (0, bottom, w), false, &count, &legend, a);
    // QGDXC-TUI-0104: the beacons transmitting now.
    let utc = m.utc_seconds(now);
    let on_air: Vec<_> = (0..beacons::FREQUENCIES.len())
        .filter_map(|band| {
            let beacon = &beacons::BEACONS[beacons::on_air(utc, band)];
            m.prefixes
                .lookup(beacon.call)
                .map(|place| (place, band_role(beacons::FREQUENCIES[band].1)))
        })
        .collect();
    let rect = Rect::new(
        1,
        top + 1,
        w.saturating_sub(2),
        bottom.saturating_sub(top + 1),
    );
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let sky = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([-180.0, 180.0])
        .y_bounds([-90.0, 90.0])
        .paint(|ctx| {
            ctx.draw(&Map {
                color: a.color(Role::Border),
                resolution: MapResolution::High,
            });
            ctx.layer();
            if let Some(figures) = m.astro.at(utc).as_ref() {
                for (lines, role) in [
                    (&figures.d_layer, Role::Dim),
                    (&figures.horizon, Role::Warning),
                ] {
                    for pair in lines.iter().flat_map(|line| line.windows(2)) {
                        ctx.draw(&Line {
                            x1: pair[0].0,
                            y1: pair[0].1,
                            x2: pair[1].0,
                            y2: pair[1].1,
                            color: a.color(role),
                        });
                    }
                }
                ctx.print(
                    figures.sun.longitude(),
                    figures.sun.latitude(),
                    Span::styled("*", a.style(Role::Warning)),
                );
                ctx.print(
                    figures.moon.longitude(),
                    figures.moon.latitude(),
                    Span::styled("o", a.style(Role::Text)),
                );
                if let Some(place) = m.astro.place() {
                    ctx.print(
                        place.longitude(),
                        place.latitude(),
                        Span::styled("+", a.style(Role::Accent)),
                    );
                }
            }
        });
    frame.render_widget(sky, rect);
    // Canvas paints labels after its layers. A second pass puts paths and
    // beacon labels above the astronomy marks as well as the terminators.
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([-180.0, 180.0])
        .y_bounds([-90.0, 90.0])
        .paint(|ctx| {
            // Oldest first, so the newest path is drawn on top.
            for (spot, role) in paths.iter().rev() {
                let (from, to) = spot.ends.expect("located spot");
                let color = a.color(*role);
                for line in super::geo::great_circle(from.place, to.place) {
                    for pair in line.windows(2) {
                        ctx.draw(&Line {
                            x1: pair[0].0,
                            y1: pair[0].1,
                            x2: pair[1].0,
                            y2: pair[1].1,
                            color,
                        });
                    }
                }
                for end in [from, to] {
                    if end.exact {
                        ctx.draw(&Points {
                            coords: &[(end.place.lon, end.place.lat)],
                            color,
                        });
                    } else {
                        ctx.draw(&Circle {
                            x: end.place.lon,
                            y: end.place.lat,
                            radius: 2.0,
                            color,
                        });
                    }
                }
            }
            ctx.layer();
            for (place, role) in &on_air {
                ctx.print(place.lon, place.lat, Span::styled("◆", a.style(*role)));
            }
        });
    frame.render_widget(canvas, rect);
}
/// A report's age, in seconds below a minute and whole minutes after.
fn age(elapsed: Duration) -> String {
    match elapsed.as_secs() {
        s @ 0..60 => format!("{s}s"),
        s => format!("{}m", s / 60),
    }
}
/// QGDXC-TUI-0103: the NCDXF/IARU beacons, on air now and recently heard.
fn beacon_view(
    frame: &mut Frame<'_>,
    (top, bottom): (u16, u16),
    m: &Model,
    now: Duration,
    right: &str,
    ribbon: Option<&ribbon::Ribbon<'_>>,
) {
    use beacons::{BEACONS, FREQUENCIES};
    let a = m.appearance;
    let w = frame.area().width;
    let utc = m.utc_seconds(now);
    ribbon::panel_top(
        frame,
        (0, top, w),
        (
            &format!(
                " NCDXF/IARU beacons · next in {}s ",
                beacons::seconds_left(utc)
            ),
            right,
        ),
        a,
        ribbon,
    );
    for y in top + 1..bottom {
        sides(frame, 0, y, w, a);
    }
    border(
        frame,
        (0, bottom, w),
        false,
        " B list ",
        " schedule: NCDXF/IARU International Beacon Project ",
        a,
    );
    fn recent(h: &Option<beacons::Heard>, now: Duration) -> Option<&beacons::Heard> {
        h.as_ref()
            .filter(|h| now.saturating_sub(h.at) <= beacons::RECENT)
    }
    let inner = w.saturating_sub(2);
    let mut y = top + 1;
    let mut line = |frame: &mut Frame<'_>, draw: &mut dyn FnMut(&mut Row<'_, '_>)| {
        if y < bottom {
            let mut row = Row::new(frame, 1, y, inner);
            draw(&mut row);
            y += 1;
        }
    };
    line(frame, &mut |row| {
        row.ui(
            " MHz     Band  On air now               Next     Last report",
            a.style(Role::Heading),
        );
    });
    for (band, (hz, name)) in FREQUENCIES.iter().enumerate() {
        let index = beacons::on_air(utc, band);
        let beacon = &BEACONS[index];
        let next = &BEACONS[(index + 1) % BEACONS.len()];
        let role = band_role(name);
        line(frame, &mut |row| {
            row.ui(
                &format!(" {:<8}", format!("{:.3}", *hz as f64 / 1e6)),
                a.style(Role::Frequency),
            );
            row.ui(&format!("{name:<6}"), a.style(role));
            row.ui(
                &format!("{:<7}", beacon.call),
                a.style(role).add_modifier(Modifier::BOLD),
            );
            row.ui(&format!("{:<18}", beacon.place), a.style(Role::Text));
            row.ui(&format!("{:<9}", next.call), a.style(Role::Dim));
            if let Some(h) = recent(&m.heard[index][band], now) {
                if let Some(snr) = h.snr_db {
                    row.ui(&format!("{snr} dB · "), a.style(snr_role(Some(snr))));
                }
                row.ui(
                    &format!("{} · ", age(now.saturating_sub(h.at))),
                    a.style(Role::Time),
                );
                row.safe(
                    &h.spotter,
                    h.spotter.chars().count().min(12),
                    false,
                    a.style(Role::Spotter),
                    true,
                );
                row.ui(" · ", a.style(Role::Dim));
                let label = m
                    .sources
                    .get(h.source)
                    .map_or("", |s| short_label(&s.label));
                row.safe(
                    label,
                    label.chars().count().min(12),
                    false,
                    a.style(Role::Dim),
                    true,
                );
            } else {
                row.ui("not heard", a.style(Role::Dim));
            }
        });
    }
    line(frame, &mut |_| {});
    line(frame, &mut |row| {
        row.ui(" Beacon  Location          ", a.style(Role::Heading));
        for (_, name) in FREQUENCIES {
            row.ui(&format!("{name:>5}"), a.style(band_role(name)));
        }
    });
    for (index, beacon) in BEACONS.iter().enumerate() {
        line(frame, &mut |row| {
            row.ui(&format!(" {:<8}", beacon.call), a.style(Role::Text));
            row.ui(&format!("{:<18}", beacon.place), a.style(Role::Dim));
            for (band, (_, name)) in FREQUENCIES.iter().enumerate() {
                match recent(&m.heard[index][band], now) {
                    Some(h) => {
                        let text = h.snr_db.map_or("+".into(), |s| s.to_string());
                        row.ui(&format!("{text:>5}"), a.style(band_role(name)));
                    }
                    None => row.ui(&format!("{:>5}", "·"), a.style(Role::Dim)),
                }
            }
        });
    }
}
fn spot_header(frame: &mut Frame<'_>, y: u16, w: u16, wide: bool, a: Appearance, src: usize) {
    let mut row = Row::new(frame, 1, y, w - 2);
    let style = a.style(Role::Heading).add_modifier(Modifier::UNDERLINED);
    row.ui(" ", style);
    for (text, width, gap, right) in if wide {
        vec![
            ("UTC", 4, 2, false),
            ("Freq kHz", FREQ_WIDE, 2, false),
            ("DX", 10, 1, false),
            ("Spotter", SPOTTER_WIDE, 2, false),
            ("Band", 4, 2, false),
            ("Mode", MODE_WIDE, 2, false),
            ("SNR", 5, 2, false),
            ("WPM", 3, 2, false),
            ("Src", src, 2, false),
        ]
    } else {
        vec![
            ("UTC", 4, 1, false),
            ("kHz", 8, 2, false),
            ("DX", 10, 1, false),
            ("Spotter", 10, 1, false),
            ("Band", 4, 1, false),
            ("Mode", 4, 1, false),
        ]
    } {
        row.safe(text, width, right, style, false);
        row.ui(&" ".repeat(gap), a.style(Role::Text));
    }
    row.ui("Comment", style);
}
fn spot_row(
    frame: &mut Frame<'_>,
    y: u16,
    w: u16,
    wide: bool,
    spot: &Spot,
    m: &Model,
    now: Duration,
) {
    let a = m.appearance;
    let human = spot.event.get("spot_kind") == Some("human");
    // QGDXC-TUI-0073: only human spots glow; a skimmer feed would keep the list flashing.
    let glow = if human {
        a.highlight(now.saturating_sub(spot.born).as_millis())
    } else {
        ratatui::style::Style::default()
    };
    for x in 1..w - 1 {
        if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
            cell.set_style(glow);
        }
    }
    let mut row = Row::new(frame, 1, y, w - 2);
    row.ui(if human { "▎" } else { " " }, a.style(Role::Accent));
    let time = spot
        .event
        .get("time_of_day")
        .unwrap_or_default()
        .replace(':', "");
    row.safe(&time, 4, false, a.style(Role::Time), true);
    row.ui(if wide { "  " } else { " " }, a.style(Role::Text));
    let freq = if spot.event.fields.contains_key("frequency_hz") {
        frequency_text(frequency(&spot.event))
    } else {
        String::new()
    };
    row.safe(
        &freq,
        if wide { FREQ_WIDE } else { 8 },
        true,
        a.style(Role::Frequency),
        true,
    );
    row.ui("  ", a.style(Role::Text));
    row.safe(
        spot.event.get("call").unwrap_or_default(),
        10,
        false,
        a.style(if human { Role::Human } else { Role::Skimmer })
            .add_modifier(if human {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
        true,
    );
    row.ui(" ", a.style(Role::Text));
    row.safe(
        spot.event.get("spotter_call").unwrap_or_default(),
        if wide { SPOTTER_WIDE } else { 10 },
        false,
        a.style(Role::Spotter),
        true,
    );
    row.ui(if wide { "  " } else { " " }, a.style(Role::Text));
    row.safe(spot.band, 4, false, a.style(band_role(spot.band)), true);
    row.ui(if wide { "  " } else { " " }, a.style(Role::Text));
    let mode = if spot.mode == "unknown" {
        ""
    } else {
        spot.mode.as_str()
    };
    row.safe(
        mode,
        if wide { MODE_WIDE } else { 4 },
        false,
        a.style(mode_role(&spot.mode)),
        true,
    );
    row.ui(if wide { "  " } else { " " }, a.style(Role::Text));
    if wide {
        let snr = integer(spot, "snr_db");
        row.safe(
            &snr.map(|n| format!("{n}dB")).unwrap_or_default(),
            5,
            true,
            a.style(snr_role(snr)),
            true,
        );
        row.ui("  ", a.style(Role::Text));
        let speed = if spot.event.get("speed_unit") == Some("wpm") {
            integer(spot, "speed")
                .map(|n| n.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        row.safe(&speed, 3, true, a.style(Role::Dim), true);
        row.ui("  ", a.style(Role::Text));
        let label = short_label(&m.sources[spot.source].label);
        let label = match m.other_copies(spot) {
            0 => label.to_owned(),
            n => format!("{label}+{n}"),
        };
        row.safe(&label, source_width(m), false, a.style(Role::Dim), true);
        row.ui("  ", a.style(Role::Text));
    }
    let remaining = row.end.saturating_sub(row.x) as usize;
    let comment = display_comment(spot, wide);
    let pota_comment;
    let comment = if let Some(reference) = spot.event.get("pota_reference") {
        pota_comment = format!("{reference} {comment}");
        &pota_comment
    } else {
        comment
    };
    row.safe(
        comment,
        remaining,
        false,
        a.style(if human { Role::Text } else { Role::Dim }),
        false,
    );
}
// Remove only a prefix corroborated by fields visible in this layout. Borrowing
// the original suffix preserves its text and leaves retained/recorded data alone.
const SPOTTER_WIDE: usize = 12;
/// Fits 10 GHz and up in kHz with its tenth, e.g. `10489520.0` (QGDXC-TUI-0011).
const FREQ_WIDE: usize = 10;
const MODE_WIDE: usize = 6;
fn short_label(label: &str) -> &str {
    label.split('.').next().unwrap_or_default()
}
/// The Src column fits the longest source label, between 3 and 8 characters, plus
/// room for a `+N` copy count while duplicates are collapsed (QGDXC-TUI-0015).
pub(crate) fn source_width(m: &Model) -> usize {
    let label = m
        .sources
        .iter()
        .map(|s| short_label(&s.label).len())
        .max()
        .unwrap_or(3)
        .clamp(3, 8);
    if m.sources.len() > 1 && !m.filters.dupes {
        label + 2
    } else {
        label
    }
}
fn display_comment(spot: &Spot, wide: bool) -> &str {
    let original = spot.event.get("comment").unwrap_or_default();
    if !wide {
        return original;
    }
    fn token(text: &str) -> (&str, &str) {
        let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
        text.split_once(|c: char| c.is_ascii_whitespace())
            .unwrap_or((text, ""))
    }
    let derive = || {
        let (mode, rest) = token(original);
        if Some(mode) != spot.event.get("mode") || mode != spot.mode || mode.len() > MODE_WIDE {
            return None;
        }
        let (snr, rest) = token(rest);
        let expected = integer(spot, "snr_db")?;
        if format!("{expected}dB").len() > 5 {
            return None;
        }
        if snr != expected.to_string() && !(expected >= 0 && snr == format!("+{expected}")) {
            return None;
        }
        let (unit, mut rest) = token(rest);
        if unit != "dB" {
            return None;
        }
        if spot.event.get("speed_unit") == Some("wpm") {
            let (speed, tail) = token(rest);
            if speed != integer(spot, "speed")?.to_string() || speed.len() > 3 {
                return None;
            }
            let (unit, tail) = token(tail);
            if unit != "WPM" {
                return None;
            }
            rest = tail;
        }
        Some(rest.trim_start_matches(|c: char| c.is_ascii_whitespace()))
    };
    // Otherwise, for a spot without typed SNR, a leading word that is exactly the
    // mode shown in this row. A skimmer prefix is all or nothing, as above.
    let mode_word = || {
        let (word, rest) = token(original);
        (integer(spot, "snr_db").is_none()
            && spot.mode != "unknown"
            && spot.mode.len() <= MODE_WIDE
            && word.eq_ignore_ascii_case(&spot.mode))
        .then(|| rest.trim_start_matches(|c: char| c.is_ascii_whitespace()))
    };
    derive().or_else(mode_word).unwrap_or(original)
}
const FILTER_FOOTER: u16 = 120;
/// From this width the source, beacons, and weather hints carry full labels.
const FULL_FOOTER: u16 = 130;
/// From this width footer hints are separated by two spaces instead of one.
const ROOMY_FOOTER: u16 = 150;
fn footer(frame: &mut Frame<'_>, y: u16, w: u16, m: &Model) {
    let a = m.appearance;
    let theme = format!("{} ", a.theme.name());
    let hints = [
        ("q", "quit"),
        ("b", "band"),
        ("m", "mode"),
        ("/", "call"),
        ("k", "kind"),
        ("d", if w >= FILTER_FOOTER { "dupes" } else { "" }),
        ("s", if w >= FILTER_FOOTER { "self" } else { "" }),
        (
            "1-8",
            match w {
                FULL_FOOTER.. => "source",
                100.. => "src",
                _ => "",
            },
        ),
        ("p", if m.paused { "resume" } else { "pause" }),
        ("l", "limits"),
        ("t", if w >= FILTER_FOOTER { "theme" } else { "" }),
        (
            "M",
            match (w >= 100, m.spots_view == SpotsView::Map) {
                (false, _) => "",
                (true, true) => "list",
                (true, false) => "map",
            },
        ),
        (
            "B",
            match (w >= FULL_FOOTER, m.spots_view == SpotsView::Beacons) {
                (false, _) => "",
                (true, true) => "list",
                (true, false) => "beacons",
            },
        ),
        (
            "W",
            match (w >= FULL_FOOTER, m.spots_view) {
                (false, _) => "",
                (true, SpotsView::Weather) => "list",
                (true, _) => "weather",
            },
        ),
        ("?", if w >= 100 { "help" } else { "" }),
    ];
    let separator = if w >= ROOMY_FOOTER { "  " } else { " " };
    let hint_width = hints
        .iter()
        .map(|(key, label)| key.len() + label.len() + usize::from(!label.is_empty()))
        .sum::<usize>()
        + (hints.len() - 1) * separator.len();
    let theme_x = w - theme.len() as u16;
    let left = u16::from(hint_width + 1 < theme_x as usize);
    let mut row = Row::new(frame, left, y, theme_x - left - 1);
    for (key, label) in hints {
        row.ui(key, a.style(Role::Accent).add_modifier(Modifier::BOLD));
        if !label.is_empty() {
            row.ui(&format!(" {label}"), a.style(Role::Dim));
        }
        row.ui(separator, a.style(Role::Dim));
    }
    put(
        frame,
        w - theme.len() as u16,
        y,
        theme.len() as u16,
        &theme,
        a.style(Role::Dim),
    );
}
