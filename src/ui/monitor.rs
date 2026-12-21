//! The system monitor drawn straight on the wallpaper in the top right corner of the desktop.

use std::time::Duration;

use smithay::utils::Point;

use super::{
    canvas::{Align, Canvas, Rect, TextStyle, scaled},
    panel::{Painter, Panel, Surface},
    theme::Color,
};
use crate::{
    services::battery::Battery,
    system_info::{HISTORY_LENGTH, SystemSample, Usage},
};

/// Width of the monitor.
pub const WIDTH_PX: i32 = 240;
/// Space between the monitor and the edges of the screen.
const MARGIN_PX: i32 = 20;
const LOGO_PX: i32 = 28;
/// Space between the logo and the distribution name.
const LOGO_GAP_PX: i32 = 10;
const HEADER_PX: i32 = 40;
/// Height of the distribution name line, which uses larger letters.
const NAME_LINE_PX: i32 = 18;
const NAME_TEXT_PX: f32 = 14.0;
const SECTION_TITLE_PX: i32 = 22;
/// Space above a section title.
const SECTION_GAP_PX: i32 = 5;
const LINE_PX: i32 = 18;
const BAR_ROW_PX: i32 = 25;
const BAR_PX: i32 = 3;
/// Space between a bar and the label above it.
const BAR_GAP_PX: i32 = 2;
const GRAPH_PX: i32 = 26;
/// Space kept between the graph line and the top and bottom of its area, so the line is never cut.
const GRAPH_EDGE_PX: i32 = 1;
const CORES_PX: i32 = 8;
const CORE_GAP_PX: i32 = 2;
/// Space under a graph or the processor columns.
const GAP_PX: i32 = 6;
/// Width of the memory column of the process list.
const SECOND_COLUMN_PX: i32 = 64;
/// Width of the processor column of the process list.
const FIRST_COLUMN_PX: i32 = 40;
const TOP_PROCESSES_SHOWN: usize = 3;
/// How solid the second, quieter text color is.
const QUIET_OPACITY: u8 = 175;
/// How dark the empty part of a bar is over the wallpaper.
const TRACK_OPACITY: u8 = 80;
const GRAPH_FILL_OPACITY: u8 = 70;
const LINE_THICKNESS_PX: f64 = 1.5;
/// The light blue Windows uses as its accent over dark backgrounds.
const ACCENT: Color = Color(0x4CC2FF);
const TRACK_COLOR: Color = Color(0x000000);
/// Share of a disk or of memory in use from which its bar turns red.
const NEARLY_FULL: f32 = 0.9;
/// Battery charge below which its bar turns red while it is not charging.
const LOW_BATTERY_PERCENT: u8 = 20;
/// The light red Windows uses for warnings over dark backgrounds.
const WARNING_COLOR: Color = Color(0xFF6B5B);
/// The second network line, for what is sent.
const SENT_COLOR: Color = Color(0xE57DE0);
const BYTES_PER_UNIT: f64 = 1024.0;
const MHZ_PER_GHZ: f32 = 1000.0;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 60 * SECONDS_PER_MINUTE;
const SECONDS_PER_DAY: u64 = 24 * SECONDS_PER_HOUR;
const PERCENT: f32 = 100.0;
/// Smallest top of the network graph, so a quiet link draws a flat line.
const MIN_GRAPH_BYTES: u64 = 64 * 1024;

/// One line of the monitor.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header {
        logo: String,
        name: String,
        detail: String,
    },
    Title(String, String),
    Text(String, String),
    Bar {
        label: String,
        value: String,
        fraction: f32,
        /// Draws the bar in red, such as for a nearly full disk or a nearly empty battery.
        is_warning: bool,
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
}

impl Row {
    fn height(&self) -> i32 {
        match self {
            Row::Header { .. } => HEADER_PX,
            Row::Title(..) | Row::Columns { is_heading: true, .. } => SECTION_TITLE_PX,
            Row::Text(..) | Row::Columns { .. } => LINE_PX,
            Row::Bar { .. } => BAR_ROW_PX,
            Row::Graph(_) | Row::TwoGraphs(..) => GRAPH_PX + GAP_PX,
            Row::Cores(_) => CORES_PX + GAP_PX,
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
            panel: Panel::new(Surface::Plain),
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

    /// Paints the monitor in the top right corner of an area and returns whether it looks different.
    pub fn repaint(&mut self, painter: &Painter, area: Rect, scale: f64, sample: &SystemSample, extras: &MonitorExtras) -> bool {
        let rows = rows_for(sample, extras);
        let content_px: i32 = rows.iter().map(Row::height).sum();
        let height = content_px.min(area.size.h - 2 * MARGIN_PX);
        let corner = (area.loc.x + area.size.w - WIDTH_PX - MARGIN_PX, area.loc.y + MARGIN_PX);
        let rect = Rect::new(corner.into(), (WIDTH_PX, height).into());
        self.panel
            .show(painter, rect, scale, rows, |canvas, rows| draw(canvas, painter, rect, rows))
    }
}

fn rows_for(sample: &SystemSample, extras: &MonitorExtras) -> Vec<Row> {
    let mut rows = identity_rows(sample);
    rows.extend(processor_rows(sample));
    rows.extend(memory_rows(sample));
    rows.extend(graphics_rows(sample));
    rows.extend(storage_rows(sample));
    rows.extend(network_rows(sample, extras.connection.as_deref()));
    rows.extend(extras.battery.map(battery_rows).unwrap_or_default());
    rows.extend(process_rows(sample));
    rows
}

fn identity_rows(sample: &SystemSample) -> Vec<Row> {
    let identity = &sample.identity;
    vec![
        Row::Header {
            logo: identity.logo.clone(),
            name: identity.distribution.clone(),
            detail: format!("Linux {}", identity.kernel),
        },
        Row::Text(
            format!("{}@{}", identity.user, identity.host),
            format!("Up {}", duration_label(sample.uptime)),
        ),
    ]
}

fn processor_rows(sample: &SystemSample) -> Vec<Row> {
    let mut details = Vec::new();
    if let Some(mhz) = sample.cpu_mhz {
        details.push(format!("{:.2} GHz", mhz as f32 / MHZ_PER_GHZ));
    }
    if let Some(celsius) = sample.cpu_celsius {
        details.push(format!("{celsius:.0} °C"));
    }
    let mut rows = vec![
        Row::Title("Processor".into(), percent_label(sample.cpu_percent)),
        Row::Text(sample.identity.cpu_model.clone(), details.join("  ")),
        Row::Graph(sample.cpu_history.iter().map(|percent| percent / PERCENT).collect()),
    ];
    if !sample.core_percents.is_empty() {
        rows.push(Row::Cores(sample.core_percents.iter().map(|percent| percent / PERCENT).collect()));
    }
    rows
}

fn memory_rows(sample: &SystemSample) -> Vec<Row> {
    let mut rows = vec![
        Row::Title("Memory".into(), percent_label(sample.memory.fraction() * PERCENT)),
        usage_bar("In use", &sample.memory),
    ];
    if sample.swap.total > 0 {
        rows.push(usage_bar("Swap", &sample.swap));
    }
    rows
}

fn graphics_rows(sample: &SystemSample) -> Vec<Row> {
    let Some(gpu) = &sample.identity.gpu else {
        return Vec::new();
    };
    let temperature = sample.gpu_celsius.map(|celsius| format!("{celsius:.0} °C")).unwrap_or_default();
    let mut rows = vec![Row::Title("Graphics".into(), temperature), Row::Text(gpu.clone(), String::new())];
    if let Some(percent) = sample.gpu_percent {
        rows.push(Row::Bar {
            label: "Usage".into(),
            value: percent_label(percent),
            fraction: percent / PERCENT,
            is_warning: false,
        });
    }
    if let Some(memory) = &sample.gpu_memory {
        rows.push(usage_bar("Video memory", memory));
    }
    rows
}

fn storage_rows(sample: &SystemSample) -> Vec<Row> {
    if sample.disks.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![Row::Title("Storage".into(), String::new())];
    rows.extend(sample.disks.iter().map(|disk| usage_bar(&disk.mount, &disk.space)));
    rows
}

fn network_rows(sample: &SystemSample, connection: Option<&str>) -> Vec<Row> {
    let Some(link) = &sample.network else {
        return vec![
            Row::Title("Network".into(), String::new()),
            Row::Text("Not connected".into(), String::new()),
        ];
    };
    let address = link.address.map(|address| address.to_string()).unwrap_or_default();
    let name = connection.map_or_else(|| link.interface.clone(), str::to_owned);
    let received = rate_label(link.received_per_second);
    let sent = rate_label(link.sent_per_second);
    let busiest = sample.received_history.iter().chain(&sample.sent_history).max();
    let graph_top = busiest.copied().unwrap_or_default().max(MIN_GRAPH_BYTES) as f32;
    let share_of_top = |history: &[u64]| history.iter().map(|bytes| *bytes as f32 / graph_top).collect();
    vec![
        Row::Title("Network".into(), address),
        Row::Text(name, format!("↓ {received}  ↑ {sent}")),
        Row::TwoGraphs(share_of_top(&sample.received_history), share_of_top(&sample.sent_history)),
    ]
}

fn battery_rows(battery: Battery) -> Vec<Row> {
    let state = if battery.is_charging { "Charging" } else { "On battery" };
    vec![
        Row::Title("Battery".into(), String::new()),
        Row::Bar {
            label: state.into(),
            value: format!("{}%", battery.percent),
            fraction: f32::from(battery.percent) / PERCENT,
            is_warning: !battery.is_charging && battery.percent < LOW_BATTERY_PERCENT,
        },
    ]
}

fn process_rows(sample: &SystemSample) -> Vec<Row> {
    let heading = Row::Columns {
        name: "Top processes".into(),
        first: "CPU".into(),
        second: "Memory".into(),
        is_heading: true,
    };
    let processes = sample.top_processes.iter().take(TOP_PROCESSES_SHOWN).map(|process| Row::Columns {
        name: process.name.clone(),
        first: percent_label(process.cpu_percent),
        second: bytes_label(process.memory_bytes),
        is_heading: false,
    });
    let [one_minute, five_minutes, fifteen_minutes] = sample.load;
    let summary = Row::Text(
        format!("Load {one_minute:.2}  {five_minutes:.2}  {fifteen_minutes:.2}"),
        format!("{} processes", sample.process_count),
    );
    std::iter::once(heading).chain(processes).chain(std::iter::once(summary)).collect()
}

fn usage_bar(label: &str, usage: &Usage) -> Row {
    Row::Bar {
        label: label.to_owned(),
        value: format!("{} of {}", bytes_label(usage.used), bytes_label(usage.total)),
        fraction: usage.fraction(),
        is_warning: usage.fraction() >= NEARLY_FULL,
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
    if days == 0 && hours == 0 {
        format!("{minutes} min")
    } else if days == 0 {
        format!("{hours} h {minutes} min")
    } else if days == 1 {
        format!("1 day {hours} h")
    } else {
        format!("{days} days {hours} h")
    }
}

/// The two text colors of the monitor, white with a shadow so they read on any wallpaper.
#[derive(Clone, Copy)]
struct Styles {
    text: TextStyle,
    quiet: TextStyle,
}

fn draw(canvas: &mut Canvas, painter: &Painter, rect: Rect, rows: &[Row]) {
    let text = TextStyle::new(canvas.palette.desktop_text);
    let styles = Styles {
        text,
        quiet: text.faded(QUIET_OPACITY),
    };
    let bottom = rect.loc.y + rect.size.h;
    let mut top = rect.loc.y;
    for row in rows {
        let height = row.height();
        if top + height > bottom {
            break;
        }
        let area = Rect::new((rect.loc.x, top).into(), (rect.size.w, height).into());
        draw_row(canvas, painter, area, row, styles);
        top += height;
    }
}

fn draw_row(canvas: &mut Canvas, painter: &Painter, area: Rect, row: &Row, styles: Styles) {
    let line = Rect::new(area.loc, (area.size.w, LINE_PX).into());
    match row {
        Row::Header { logo, name, detail } => draw_header(canvas, painter, area, [name, detail], logo, styles),
        Row::Title(title, right) => {
            let title_line = Rect::new(area.loc + Point::from((0, SECTION_GAP_PX)), line.size);
            canvas.shadowed_text(title, title_line, styles.text.bold());
            canvas.shadowed_text(right, title_line, styles.quiet.aligned(Align::Right));
        }
        Row::Text(left, right) => draw_text_line(canvas, line, left, right, styles),
        Row::Bar {
            label,
            value,
            fraction,
            is_warning,
        } => {
            canvas.shadowed_text(label, line, styles.text);
            canvas.shadowed_text(value, line, styles.quiet.aligned(Align::Right));
            let track = Rect::new(area.loc + Point::from((0, LINE_PX + BAR_GAP_PX)), (area.size.w, BAR_PX).into());
            draw_bar(canvas, track, *fraction, *is_warning);
        }
        Row::Graph(values) => draw_graph_line(canvas, graph_area(area), values, ACCENT, true),
        Row::TwoGraphs(received, sent) => {
            draw_graph_line(canvas, graph_area(area), received, ACCENT, true);
            draw_graph_line(canvas, graph_area(area), sent, SENT_COLOR, false);
        }
        Row::Cores(values) => draw_cores(canvas, Rect::new(area.loc, (area.size.w, CORES_PX).into()), values),
        Row::Columns {
            name,
            first,
            second,
            is_heading,
        } => draw_columns(canvas, area, [name, first, second], *is_heading, styles),
    }
}

/// Draws the distribution logo with its name and a detail line beside it.
fn draw_header(canvas: &mut Canvas, painter: &Painter, area: Rect, [name, detail]: [&str; 2], logo: &str, styles: Styles) {
    if let Some(bitmap) = painter.icons.named(logo, scaled(LOGO_PX, canvas.scale)) {
        canvas.bitmap(&bitmap, area.loc);
    }
    let text_left = area.loc.x + LOGO_PX + LOGO_GAP_PX;
    let text_width = area.size.w - LOGO_PX - LOGO_GAP_PX;
    let name_line = Rect::new((text_left, area.loc.y).into(), (text_width, NAME_LINE_PX).into());
    let detail_line = Rect::new((text_left, area.loc.y + NAME_LINE_PX).into(), (text_width, LINE_PX).into());
    canvas.shadowed_text(name, name_line, styles.text.bold().sized(NAME_TEXT_PX));
    canvas.shadowed_text(detail, detail_line, styles.quiet);
}

/// Draws text on the left and quieter text on the right, cutting the left text before it reaches the right one.
fn draw_text_line(canvas: &mut Canvas, line: Rect, left: &str, right: &str, styles: Styles) {
    let right_px = if right.is_empty() {
        0
    } else {
        canvas.text_width(right, styles.quiet.weight) + GAP_PX
    };
    canvas.shadowed_text(left, Rect::new(line.loc, (line.size.w - right_px, LINE_PX).into()), styles.text);
    canvas.shadowed_text(right, line, styles.quiet.aligned(Align::Right));
}

/// Draws a name and two right-aligned number columns, bold when it is the heading of the list.
fn draw_columns(canvas: &mut Canvas, area: Rect, [name, first, second]: [&str; 3], is_heading: bool, styles: Styles) {
    let (name_style, top) = if is_heading {
        (styles.text.bold(), area.loc.y + SECTION_GAP_PX)
    } else {
        (styles.text, area.loc.y)
    };
    let line = Rect::new((area.loc.x, top).into(), (area.size.w, LINE_PX).into());
    let first_area = Rect::new(line.loc, (line.size.w - SECOND_COLUMN_PX, LINE_PX).into());
    let name_area = Rect::new(line.loc, (first_area.size.w - FIRST_COLUMN_PX, LINE_PX).into());
    canvas.shadowed_text(name, name_area, name_style);
    canvas.shadowed_text(first, first_area, styles.quiet.aligned(Align::Right));
    canvas.shadowed_text(second, line, styles.quiet.aligned(Align::Right));
}

fn graph_area(row: Rect) -> Rect {
    Rect::new(row.loc, (row.size.w, GRAPH_PX).into())
}

/// Draws a thin rounded bar that fills from the left with the accent color, or red as a warning.
fn draw_bar(canvas: &mut Canvas, track: Rect, fraction: f32, is_warning: bool) {
    let corner_px = BAR_PX / 2;
    canvas.tint(track, corner_px, TRACK_COLOR, TRACK_OPACITY);
    let fraction = fraction.clamp(0.0, 1.0);
    let filled_px = (track.size.w as f32 * fraction).round() as i32;
    if filled_px > 0 {
        let color = if is_warning { WARNING_COLOR } else { ACCENT };
        canvas.round_fill(Rect::new(track.loc, (filled_px, track.size.h).into()), corner_px, color);
    }
}

/// Draws the last minute of values from left to right, the newest at the right edge.
fn draw_graph_line(canvas: &mut Canvas, graph: Rect, values: &[f32], color: Color, has_fill: bool) {
    let gaps_between_samples = (HISTORY_LENGTH - 1) as f64;
    let step = f64::from(graph.size.w) / gaps_between_samples;
    let first_x = f64::from(graph.loc.x + graph.size.w) - step * values.len().saturating_sub(1) as f64;
    let baseline = f64::from(graph.loc.y + graph.size.h - GRAPH_EDGE_PX);
    let usable_height = f64::from(graph.size.h - 2 * GRAPH_EDGE_PX);
    let point = |index: usize, value: f32| {
        let x = first_x + step * index as f64;
        let y = baseline - f64::from(value.clamp(0.0, 1.0)) * usable_height;
        (x, y)
    };
    if has_fill {
        let column_px = step.ceil() as i32;
        for (index, value) in values.iter().enumerate() {
            let (x, top) = point(index, *value);
            let corner = Point::from((x.round() as i32 - column_px, top.round() as i32));
            let column = Rect::new(corner, (column_px, (baseline - top).round() as i32).into());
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
    for (index, value) in values.iter().enumerate() {
        let x = area.loc.x + index as i32 * (width + CORE_GAP_PX);
        canvas.tint(
            Rect::new((x, area.loc.y).into(), (width, area.size.h).into()),
            0,
            TRACK_COLOR,
            TRACK_OPACITY,
        );
        let filled_px = (area.size.h as f32 * value.clamp(0.0, 1.0)).round() as i32;
        if filled_px > 0 {
            let top = Point::from((x, area.loc.y + area.size.h - filled_px));
            canvas.fill(Rect::new(top, (width, filled_px).into()), ACCENT);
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
        assert_eq!(duration_label(Duration::from_secs(86_400 + 3600)), "1 day 1 h");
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
        assert!(rows.contains(&Row::Title("Network".into(), "192.168.1.20".into())));
        assert!(rows.contains(&Row::Text("wlan0".into(), "↓ 2.0 KB/s  ↑ 0 B/s".into())));
        let is_process_heading = |row: &Row| matches!(row, Row::Columns { is_heading: true, name, .. } if name == "Top processes");
        assert!(rows.iter().any(is_process_heading));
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
        assert!(rows.iter().any(|row| matches!(row, Row::Text(name, _) if name == "Home Wi-Fi")));
        let charging = |row: &Row| matches!(row, Row::Bar { label, is_warning: false, .. } if label == "Charging");
        assert!(rows.iter().any(charging));
        let low = battery_rows(Battery {
            percent: 10,
            is_charging: false,
        });
        assert!(low.iter().any(|row| matches!(row, Row::Bar { is_warning: true, .. })));
        let full_disk = |row: &Row| matches!(row, Row::Bar { label, is_warning: true, .. } if label == "/");
        assert!(rows.iter().any(full_disk));
    }
}
