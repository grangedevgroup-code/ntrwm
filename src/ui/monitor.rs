//! The system monitor card in the top right corner of the desktop.

use std::time::Duration;

use smithay::utils::Point;

use super::{
    canvas::{Align, Canvas, Rect, TextStyle, inset, scaled},
    panel::{Painter, Panel, Surface},
    theme::Color,
};
use crate::{
    services::battery::Battery,
    system_info::{HISTORY_LENGTH, SystemSample, Usage},
};

/// Width of the card.
pub const WIDTH_PX: i32 = 320;
/// Space between the card and the edges of the screen.
const MARGIN_PX: i32 = 16;
const PADDING_PX: i32 = 16;
const LOGO_PX: i32 = 40;
const HEADER_PX: i32 = 52;
const SECTION_TITLE_PX: i32 = 30;
const LINE_PX: i32 = 20;
const VALUE_PX: i32 = 34;
const VALUE_TEXT_PX: f32 = 26.0;
const NAME_TEXT_PX: f32 = 16.0;
const TITLE_TEXT_PX: f32 = 13.0;
const BAR_ROW_PX: i32 = 34;
const BAR_PX: i32 = 4;
const GRAPH_PX: i32 = 56;
const CORES_PX: i32 = 28;
const CORE_GAP_PX: i32 = 4;
const CORE_CORNER_PX: i32 = 2;
/// Width of the memory column of the process list.
const SECOND_COLUMN_PX: i32 = 76;
/// Width of the processor column of the process list.
const FIRST_COLUMN_PX: i32 = 48;
const CORE_TRACK_OPACITY: u8 = 18;
const GAP_PX: i32 = 8;
const GRID_LINES: i32 = 4;
const TRACK_OPACITY: u8 = 40;
const GRID_OPACITY: u8 = 22;
const GRAPH_FILL_OPACITY: u8 = 60;
const LINE_THICKNESS_PX: f64 = 1.5;
/// Share of a disk or of memory in use from which its bar turns red.
const NEARLY_FULL: f32 = 0.9;
/// The red that Windows uses for drives that are almost full.
const NEARLY_FULL_COLOR: Color = Color(0xC42B1C);
/// The second network line, for what is sent.
const SENT_COLOR: Color = Color(0xC239B3);
const BYTES_PER_UNIT: f64 = 1024.0;
const MHZ_PER_GHZ: f32 = 1000.0;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 60 * SECONDS_PER_MINUTE;
const SECONDS_PER_DAY: u64 = 24 * SECONDS_PER_HOUR;
const PERCENT: f32 = 100.0;
/// Smallest top of the network graph, so a quiet link draws a flat line.
const MIN_GRAPH_BYTES: u64 = 64 * 1024;

/// One line of the card.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header {
        logo: String,
        name: String,
        detail: String,
    },
    Title(String, String),
    Text(String, String),
    Value(String, String),
    Bar {
        label: String,
        value: String,
        fraction: f32,
    },
    Graph(Vec<f32>),
    TwoGraphs(Vec<f32>, Vec<f32>),
    Cores(Vec<f32>),
    /// A line with a name and two right-aligned number columns.
    Columns {
        name: String,
        first: String,
        second: String,
        is_heading: bool,
    },
    Gap,
}

impl Row {
    fn height(&self) -> i32 {
        match self {
            Row::Header { .. } => HEADER_PX,
            Row::Title(..) => SECTION_TITLE_PX,
            Row::Text(..) => LINE_PX,
            Row::Value(..) => VALUE_PX,
            Row::Bar { .. } => BAR_ROW_PX,
            Row::Graph(_) | Row::TwoGraphs(..) => GRAPH_PX + GAP_PX,
            Row::Cores(_) => CORES_PX + GAP_PX,
            Row::Columns { is_heading: true, .. } => SECTION_TITLE_PX,
            Row::Columns { .. } => LINE_PX,
            Row::Gap => GAP_PX,
        }
    }
}

/// Extra facts the shell knows and the sampler does not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorExtras {
    pub battery: Option<Battery>,
    /// Name of the active network connection, such as the Wi-Fi network.
    pub connection: Option<String>,
}

pub struct SystemMonitor {
    panel: Panel<Vec<Row>>,
}

impl Default for SystemMonitor {
    fn default() -> Self {
        Self {
            panel: Panel::new(Surface::Flyout),
        }
    }
}

impl SystemMonitor {
    pub fn panel(&self) -> &Panel<Vec<Row>> {
        &self.panel
    }

    pub fn hide(&mut self) -> bool {
        self.panel.hide()
    }

    /// Paints the card in the top right corner of an area and returns whether it looks different.
    pub fn repaint(&mut self, painter: &Painter, area: Rect, scale: f64, sample: &SystemSample, extras: &MonitorExtras) -> bool {
        let rows = rows_for(sample, extras);
        let content_px: i32 = rows.iter().map(Row::height).sum();
        let height = (content_px + 2 * PADDING_PX).min(area.size.h - 2 * MARGIN_PX);
        let corner = (area.loc.x + area.size.w - WIDTH_PX - MARGIN_PX, area.loc.y + MARGIN_PX);
        let rect = Rect::new(corner.into(), (WIDTH_PX, height).into());
        self.panel
            .show(painter, rect, scale, rows, |canvas, rows| draw(canvas, painter, rect, rows))
    }
}

fn rows_for(sample: &SystemSample, extras: &MonitorExtras) -> Vec<Row> {
    let identity = &sample.identity;
    let mut rows = vec![
        Row::Header {
            logo: identity.logo.clone(),
            name: identity.distribution.clone(),
            detail: format!("Linux {}", identity.kernel),
        },
        Row::Text(
            format!("{}@{}", identity.user, identity.host),
            format!("Up {}", duration_label(sample.uptime)),
        ),
        Row::Gap,
    ];
    let mut cpu_detail = Vec::new();
    if let Some(mhz) = sample.cpu_mhz {
        cpu_detail.push(format!("{:.2} GHz", mhz as f32 / MHZ_PER_GHZ));
    }
    if let Some(celsius) = sample.cpu_celsius {
        cpu_detail.push(format!("{celsius:.0} °C"));
    }
    rows.extend([
        Row::Title("Processor".into(), format!("{} cores", sample.core_percents.len())),
        Row::Text(identity.cpu_model.clone(), String::new()),
        Row::Value(percent_label(sample.cpu_percent), cpu_detail.join("  ")),
        Row::Graph(sample.cpu_history.iter().map(|percent| percent / PERCENT).collect()),
    ]);
    if !sample.core_percents.is_empty() {
        rows.push(Row::Cores(sample.core_percents.iter().map(|percent| percent / PERCENT).collect()));
    }
    rows.push(Row::Title("Memory".into(), percent_label(sample.memory.fraction() * PERCENT)));
    rows.push(usage_bar("In use", &sample.memory));
    if sample.swap.total > 0 {
        rows.push(usage_bar("Swap", &sample.swap));
    }
    if let Some(gpu) = &identity.gpu {
        let temperature = sample.gpu_celsius.map(|celsius| format!("{celsius:.0} °C")).unwrap_or_default();
        rows.push(Row::Title("Graphics".into(), temperature));
        rows.push(Row::Text(gpu.clone(), String::new()));
        if let Some(percent) = sample.gpu_percent {
            rows.push(Row::Bar {
                label: "Usage".into(),
                value: percent_label(percent),
                fraction: percent / PERCENT,
            });
        }
        if let Some(memory) = &sample.gpu_memory {
            rows.push(usage_bar("Video memory", memory));
        }
    }
    if !sample.disks.is_empty() {
        rows.push(Row::Title("Storage".into(), String::new()));
        rows.extend(sample.disks.iter().map(|disk| usage_bar(&disk.mount, &disk.space)));
    }
    rows.push(Row::Title("Network".into(), String::new()));
    match &sample.network {
        Some(link) => {
            let name = extras.connection.clone().unwrap_or_else(|| link.interface.clone());
            let address = link.address.map(|address| address.to_string()).unwrap_or_default();
            rows.push(Row::Text(name, address));
            let rates = format!(
                "↓ {}   ↑ {}",
                rate_label(link.received_per_second),
                rate_label(link.sent_per_second)
            );
            rows.push(Row::Text(rates, String::new()));
            let busiest = sample.received_history.iter().chain(&sample.sent_history).copied().max();
            let top = busiest.unwrap_or_default().max(MIN_GRAPH_BYTES);
            let share = |history: &[u64]| history.iter().map(|bytes| *bytes as f32 / top as f32).collect();
            rows.push(Row::TwoGraphs(share(&sample.received_history), share(&sample.sent_history)));
        }
        None => rows.push(Row::Text("Not connected".into(), String::new())),
    }
    if let Some(battery) = extras.battery {
        let state = if battery.is_charging { "Charging" } else { "On battery" };
        rows.push(Row::Title("Battery".into(), String::new()));
        rows.push(Row::Bar {
            label: state.into(),
            value: format!("{}%", battery.percent),
            fraction: f32::from(battery.percent) / PERCENT,
        });
    }
    rows.push(Row::Columns {
        name: "Top processes".into(),
        first: "CPU".into(),
        second: "Memory".into(),
        is_heading: true,
    });
    rows.extend(sample.top_processes.iter().map(|process| Row::Columns {
        name: process.name.clone(),
        first: percent_label(process.cpu_percent),
        second: bytes_label(process.memory_bytes),
        is_heading: false,
    }));
    rows.push(Row::Gap);
    let [one, five, fifteen] = sample.load;
    rows.push(Row::Text(
        format!("Load {one:.2}  {five:.2}  {fifteen:.2}"),
        format!("{} processes", sample.process_count),
    ));
    rows
}

fn usage_bar(label: &str, usage: &Usage) -> Row {
    Row::Bar {
        label: label.to_owned(),
        value: format!("{} of {}", bytes_label(usage.used), bytes_label(usage.total)),
        fraction: usage.fraction(),
    }
}

fn percent_label(percent: f32) -> String {
    format!("{percent:.0}%")
}

/// Returns a size with the largest unit that keeps it above one, such as 6.2 GB.
pub fn bytes_label(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= BYTES_PER_UNIT && unit + 1 < UNITS.len() {
        value /= BYTES_PER_UNIT;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn rate_label(bytes_per_second: u64) -> String {
    format!("{}/s", bytes_label(bytes_per_second))
}

/// Returns a running time such as 3 days 4 h or 2 h 14 min.
pub fn duration_label(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let days = seconds / SECONDS_PER_DAY;
    let hours = seconds % SECONDS_PER_DAY / SECONDS_PER_HOUR;
    let minutes = seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE;
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        (1, _) => format!("1 day {hours} h"),
        _ => format!("{days} days {hours} h"),
    }
}

fn draw(canvas: &mut Canvas, painter: &Painter, rect: Rect, rows: &[Row]) {
    canvas.glass_panel(rect);
    let palette = canvas.palette;
    let inner = inset(rect, PADDING_PX);
    let mut y = inner.loc.y;
    let bottom = inner.loc.y + inner.size.h;
    let text = TextStyle::new(palette.face_text);
    let quiet = TextStyle::new(palette.disabled_text);
    for row in rows {
        let height = row.height();
        if y + height > bottom {
            break;
        }
        let area = Rect::new((inner.loc.x, y).into(), (inner.size.w, height).into());
        let line = Rect::new(area.loc, (area.size.w, LINE_PX).into());
        match row {
            Row::Header { logo, name, detail } => {
                if let Some(bitmap) = painter.icons.named(logo, scaled(LOGO_PX, canvas.scale)) {
                    canvas.bitmap(&bitmap, area.loc);
                }
                let left = area.loc.x + LOGO_PX + GAP_PX + GAP_PX / 2;
                let width = area.size.w - LOGO_PX - GAP_PX;
                let name_line = Rect::new((left, y).into(), (width, LINE_PX + 2).into());
                canvas.text(name, name_line, text.bold().sized(NAME_TEXT_PX));
                canvas.text(detail, Rect::new((left, y + LINE_PX + 2).into(), (width, LINE_PX).into()), quiet);
            }
            Row::Title(title, right) => {
                let title_line = Rect::new((area.loc.x, y + GAP_PX).into(), (area.size.w, LINE_PX).into());
                canvas.text(title, title_line, text.bold().sized(TITLE_TEXT_PX));
                canvas.text(right, title_line, quiet.aligned(Align::Right));
            }
            Row::Text(left, right) => {
                let right_px = if right.is_empty() {
                    0
                } else {
                    canvas.text_width(right, text.weight) + GAP_PX
                };
                canvas.text(left, Rect::new(area.loc, (area.size.w - right_px, LINE_PX).into()), text);
                canvas.text(right, line, quiet.aligned(Align::Right));
            }
            Row::Value(value, detail) => {
                canvas.text(value, area, text.light().sized(VALUE_TEXT_PX));
                let detail_line = Rect::new((area.loc.x, y + VALUE_PX - LINE_PX).into(), (area.size.w, LINE_PX).into());
                canvas.text(detail, detail_line, quiet.aligned(Align::Right));
            }
            Row::Bar { label, value, fraction } => {
                canvas.text(label, line, text);
                canvas.text(value, line, quiet.aligned(Align::Right));
                let track = Rect::new((area.loc.x, y + LINE_PX + 2).into(), (area.size.w, BAR_PX).into());
                draw_bar(canvas, track, *fraction);
            }
            Row::Graph(values) => {
                let graph = Rect::new(area.loc, (area.size.w, GRAPH_PX).into());
                draw_graph_frame(canvas, graph);
                draw_graph_line(canvas, graph, values, palette.selection, true);
            }
            Row::TwoGraphs(received, sent) => {
                let graph = Rect::new(area.loc, (area.size.w, GRAPH_PX).into());
                draw_graph_frame(canvas, graph);
                draw_graph_line(canvas, graph, received, palette.selection, true);
                draw_graph_line(canvas, graph, sent, SENT_COLOR, false);
            }
            Row::Cores(values) => draw_cores(canvas, Rect::new(area.loc, (area.size.w, CORES_PX).into()), values),
            Row::Columns {
                name,
                first,
                second,
                is_heading,
            } => {
                let (left_style, right_style, top) = if *is_heading {
                    (text.bold().sized(TITLE_TEXT_PX), quiet, y + GAP_PX)
                } else {
                    (text, quiet, y)
                };
                let column_line = Rect::new((area.loc.x, top).into(), (area.size.w, LINE_PX).into());
                let first_area = Rect::new(column_line.loc, (area.size.w - SECOND_COLUMN_PX, LINE_PX).into());
                let name_area = Rect::new(column_line.loc, (first_area.size.w - FIRST_COLUMN_PX, LINE_PX).into());
                canvas.text(name, name_area, left_style);
                canvas.text(first, first_area, right_style.aligned(Align::Right));
                canvas.text(second, column_line, right_style.aligned(Align::Right));
            }
            Row::Gap => {}
        }
        y += height;
    }
}

/// Draws a thin rounded bar that fills from the left with the accent color.
fn draw_bar(canvas: &mut Canvas, track: Rect, fraction: f32) {
    let palette = canvas.palette;
    let corner_px = BAR_PX / 2;
    canvas.tint(track, corner_px, palette.face_text, TRACK_OPACITY);
    let fraction = fraction.clamp(0.0, 1.0);
    let filled = (track.size.w as f32 * fraction).round() as i32;
    if filled > 0 {
        let color = if fraction >= NEARLY_FULL {
            NEARLY_FULL_COLOR
        } else {
            palette.selection
        };
        canvas.round_fill(Rect::new(track.loc, (filled, track.size.h).into()), corner_px, color);
    }
}

fn draw_graph_frame(canvas: &mut Canvas, graph: Rect) {
    let palette = canvas.palette;
    for line in 1..GRID_LINES {
        let y = graph.loc.y + graph.size.h * line / GRID_LINES;
        let grid_line = Rect::new((graph.loc.x, y).into(), (graph.size.w, canvas.line_px()).into());
        canvas.tint(grid_line, 0, palette.face_text, GRID_OPACITY);
    }
    canvas.outline(graph, canvas.metrics.control_corner_px, palette.outline);
}

/// Draws the last minute of values from left to right, the newest at the right edge.
fn draw_graph_line(canvas: &mut Canvas, graph: Rect, values: &[f32], color: Color, has_fill: bool) {
    let step = f64::from(graph.size.w) / (HISTORY_LENGTH - 1) as f64;
    let first_x = f64::from(graph.loc.x + graph.size.w) - step * values.len().saturating_sub(1) as f64;
    let bottom = f64::from(graph.loc.y + graph.size.h - 1);
    let height = f64::from(graph.size.h - 2);
    let point = |index: usize, value: f32| (first_x + step * index as f64, bottom - f64::from(value.clamp(0.0, 1.0)) * height);
    if has_fill {
        let column_px = step.ceil() as i32;
        for (index, value) in values.iter().enumerate() {
            let (x, top) = point(index, *value);
            let corner = Point::from((x.round() as i32 - column_px, top.round() as i32));
            let column = Rect::new(corner, (column_px, (bottom - top).round() as i32).into());
            if let Some(inside) = column.intersection(graph) {
                canvas.tint(inside, 0, color, GRAPH_FILL_OPACITY);
            }
        }
    }
    for (index, pair) in values.windows(2).enumerate() {
        canvas.line(point(index, pair[0]), point(index + 1, pair[1]), LINE_THICKNESS_PX, color);
    }
}

/// Draws one short column for each processor, filled from the bottom.
fn draw_cores(canvas: &mut Canvas, area: Rect, values: &[f32]) {
    let count = values.len() as i32;
    let width = ((area.size.w + CORE_GAP_PX) / count - CORE_GAP_PX).max(1);
    let palette = canvas.palette;
    for (index, value) in values.iter().enumerate() {
        let x = area.loc.x + index as i32 * (width + CORE_GAP_PX);
        let column = Rect::new((x, area.loc.y).into(), (width, area.size.h).into());
        canvas.tint(column, CORE_CORNER_PX, palette.face_text, CORE_TRACK_OPACITY);
        let filled = (area.size.h as f32 * value.clamp(0.0, 1.0)).round() as i32;
        if filled > 0 {
            let top = Point::from((x, area.loc.y + area.size.h - filled));
            canvas.round_fill(Rect::new(top, (width, filled).into()), CORE_CORNER_PX, palette.selection);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_info::{Disk, NetworkLink, SystemIdentity};

    fn sample() -> SystemSample {
        SystemSample {
            identity: SystemIdentity {
                distribution: "Arch Linux".into(),
                logo: "archlinux-logo".into(),
                kernel: "7.3.9-arch1-1".into(),
                host: "desk".into(),
                user: "sam".into(),
                cpu_model: "AMD Ryzen 5".into(),
                gpu: None,
            },
            core_percents: vec![10.0, 20.0],
            memory: Usage { used: 6, total: 10 },
            disks: vec![Disk {
                mount: "/".into(),
                space: Usage { used: 95, total: 100 },
            }],
            network: Some(NetworkLink {
                interface: "wlan0".into(),
                address: Some("192.168.1.20".parse().unwrap()),
                received_per_second: 2048,
                sent_per_second: 0,
            }),
            ..SystemSample::default()
        }
    }

    #[test]
    fn sizes_and_times_read_like_task_manager() {
        assert_eq!(bytes_label(512), "512 B");
        assert_eq!(bytes_label(6_657_199_309), "6.2 GB");
        assert_eq!(rate_label(1536), "1.5 KB/s");
        assert_eq!(duration_label(Duration::from_secs(14 * 60)), "14 min");
        assert_eq!(duration_label(Duration::from_secs(2 * 3600 + 14 * 60)), "2 h 14 min");
        assert_eq!(duration_label(Duration::from_secs(3 * 86_400 + 4 * 3600)), "3 days 4 h");
    }

    #[test]
    fn rows_leave_out_what_the_machine_does_not_have() {
        let rows = rows_for(&sample(), &MonitorExtras::default());
        let titles: Vec<&str> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Title(title, _) => Some(title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["Processor", "Memory", "Storage", "Network"]);
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::Columns { is_heading: true, name, .. } if name == "Top processes"))
        );
        assert!(rows.contains(&Row::Text("wlan0".into(), "192.168.1.20".into())));
    }

    #[test]
    fn a_battery_and_a_named_connection_are_shown_when_known() {
        let extras = MonitorExtras {
            battery: Some(Battery {
                percent: 80,
                is_charging: true,
            }),
            connection: Some("Home Wi-Fi".into()),
        };
        let rows = rows_for(&sample(), &extras);
        assert!(rows.contains(&Row::Text("Home Wi-Fi".into(), "192.168.1.20".into())));
        assert!(rows.iter().any(|row| matches!(row, Row::Bar { label, .. } if label == "Charging")));
    }
}
