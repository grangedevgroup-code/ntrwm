//! Small windows drawn by the desktop itself, such as Run and Shut Down.

use smithay::{
    input::keyboard::Keysym,
    utils::{Logical, Point},
};

use super::{
    canvas::{Align, Canvas, Edge, Rect, TextStyle, inset, scaled},
    frame::{ButtonState, FramePart, draw_cross, draw_title_button, title_layout},
    panel::{Painter, Panel, Surface},
    text::Weight,
    theme::{Color, Look, Theme, metrics},
};

const CHECK_BOX_PX: i32 = 13;
const FIELD_PADDING_PX: i32 = 5;
const HIDDEN_CHARACTER: &str = "\u{2022}";
const MAX_TEXT_CHARACTERS: usize = 2048;

#[derive(Clone, Debug, PartialEq)]
pub enum Widget {
    Label(String),
    Icon(&'static str),
    Button(String),
    Radio {
        label: String,
        is_on: bool,
    },
    Check {
        label: String,
        is_on: bool,
    },
    Text {
        value: String,
        cursor: usize,
        is_secret: bool,
        is_all_selected: bool,
    },
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    Group(String),
}

impl Widget {
    pub fn text(value: &str) -> Self {
        Widget::Text {
            value: value.to_owned(),
            cursor: value.chars().count(),
            is_secret: false,
            is_all_selected: !value.is_empty(),
        }
    }

    pub fn secret() -> Self {
        Widget::Text {
            value: String::new(),
            cursor: 0,
            is_secret: true,
            is_all_selected: false,
        }
    }

    fn takes_focus(&self) -> bool {
        !matches!(self, Widget::Label(_) | Widget::Icon(_) | Widget::Group(_))
    }
}

/// A widget and its place relative to the area under the title bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub widget: Widget,
    pub rect: Rect,
}

impl Control {
    pub fn new(widget: Widget, position: (i32, i32), size: (i32, i32)) -> Self {
        Self {
            widget,
            rect: Rect::new(position.into(), size.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct DialogModel {
    title: String,
    icon: &'static str,
    controls: Vec<Control>,
    focus: Option<usize>,
    /// The button held down with the mouse, if the pointer is still over it.
    pressed: Option<Part>,
    is_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Title,
    Close,
    Control(usize),
    Background,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogEvent {
    None,
    /// The user pressed a button, or a check box or radio button changed.
    Activated(usize),
    /// A list of choices should open under this area.
    OpenChoices(usize),
    Cancel,
    Paste,
}

pub struct Dialog<K> {
    pub kind: K,
    model: DialogModel,
    rect: Rect,
    theme: Theme,
    /// Size of the area below the title bar.
    content_px: (i32, i32),
    held: Option<Part>,
    /// Distance from the window corner to the pointer while the title bar is dragged.
    drag_offset: Option<Point<i32, Logical>>,
    /// Index of the button that Enter presses.
    default_button: Option<usize>,
    panel: Panel<DialogModel>,
}

impl<K> Dialog<K> {
    pub fn new(kind: K, title: &str, icon: &'static str, size: (i32, i32), controls: Vec<Control>, screen: Rect, theme: Theme) -> Self {
        let (width, height) = window_size(size, theme);
        let corner = (
            screen.loc.x + (screen.size.w - width) / 2,
            screen.loc.y + (screen.size.h - height) / 2,
        );
        let default_button = controls.iter().position(|control| matches!(control.widget, Widget::Button(_)));
        let mut dialog = Self {
            kind,
            model: DialogModel {
                title: title.to_owned(),
                icon,
                controls,
                focus: None,
                pressed: None,
                is_active: true,
            },
            rect: Rect::new(corner.into(), (width, height).into()),
            theme,
            content_px: size,
            held: None,
            drag_offset: None,
            default_button,
            panel: Panel::new(Surface::Window),
        };
        dialog.model.focus = dialog.first_focus();
        dialog
    }

    fn first_focus(&self) -> Option<usize> {
        let controls = &self.model.controls;
        let chosen = controls
            .iter()
            .position(|control| matches!(control.widget, Widget::Text { .. } | Widget::Radio { is_on: true, .. }));
        chosen.or_else(|| controls.iter().position(|control| control.widget.takes_focus()))
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    pub fn move_inside(&mut self, screen: Rect) {
        self.rect = super::menu::keep_inside(self.rect, screen);
    }

    pub fn set_active(&mut self, is_active: bool) {
        self.model.is_active = is_active;
    }

    pub fn widget(&self, index: usize) -> &Widget {
        &self.model.controls[index].widget
    }

    pub fn set_widget(&mut self, index: usize, widget: Widget) {
        self.model.controls[index].widget = widget;
    }

    pub fn text(&self, index: usize) -> &str {
        match self.widget(index) {
            Widget::Text { value, .. } => value,
            _ => "",
        }
    }

    pub fn is_on(&self, index: usize) -> bool {
        matches!(
            self.widget(index),
            Widget::Radio { is_on: true, .. } | Widget::Check { is_on: true, .. }
        )
    }

    pub fn selected(&self, index: usize) -> usize {
        match self.widget(index) {
            Widget::Choice { selected, .. } => *selected,
            _ => 0,
        }
    }

    pub fn select(&mut self, index: usize, option: usize) {
        if let Widget::Choice { selected, options } = &mut self.model.controls[index].widget {
            *selected = option.min(options.len().saturating_sub(1));
        }
    }

    /// Returns where a control is on the desktop.
    pub fn control_rect(&self, index: usize) -> Rect {
        let rect = self.model.controls[index].rect;
        Rect::new(rect.loc + self.content_origin(), rect.size)
    }

    fn content_origin(&self) -> Point<i32, Logical> {
        let sizes = self.theme.metrics();
        self.rect.loc + Point::from((sizes.border_px, sizes.border_px + sizes.title_bar_px))
    }

    pub fn contains(&self, position: Point<f64, Logical>) -> bool {
        self.rect.to_f64().contains(position)
    }

    fn part_at(&self, position: Point<f64, Logical>) -> Part {
        let layout = title_layout(self.rect, false, self.theme);
        if layout.close.to_f64().contains(position) {
            return Part::Close;
        }
        if layout.bar.to_f64().contains(position) {
            return Part::Title;
        }
        let is_hit =
            |index: &usize| self.model.controls[*index].widget.takes_focus() && self.control_rect(*index).to_f64().contains(position);
        (0..self.model.controls.len()).find(is_hit).map_or(Part::Background, Part::Control)
    }

    pub fn pointer_pressed(&mut self, position: Point<f64, Logical>) -> DialogEvent {
        let part = self.part_at(position);
        self.held = Some(part);
        match part {
            Part::Title => self.drag_offset = Some(position.to_i32_round() - self.rect.loc),
            Part::Close => self.model.pressed = Some(part),
            Part::Control(index) => {
                self.model.focus = Some(index);
                match &mut self.model.controls[index].widget {
                    Widget::Choice { .. } => {
                        self.held = None;
                        return DialogEvent::OpenChoices(index);
                    }
                    Widget::Text {
                        is_all_selected,
                        value,
                        cursor,
                        ..
                    } => {
                        *is_all_selected = false;
                        *cursor = value.chars().count();
                    }
                    _ => self.model.pressed = Some(part),
                }
            }
            Part::Background => {}
        }
        DialogEvent::None
    }

    pub fn pointer_moved(&mut self, position: Point<f64, Logical>) {
        if let Some(offset) = self.drag_offset {
            self.rect.loc = position.to_i32_round() - offset;
            return;
        }
        if let Some(held) = self.held
            && !matches!(held, Part::Background | Part::Title)
        {
            self.model.pressed = (self.part_at(position) == held).then_some(held);
        }
    }

    pub fn pointer_released(&mut self) -> DialogEvent {
        self.held = None;
        self.drag_offset = None;
        match self.model.pressed.take() {
            Some(Part::Close) => DialogEvent::Cancel,
            Some(Part::Control(index)) => self.activate(index),
            _ => DialogEvent::None,
        }
    }

    pub fn key_pressed(&mut self, key: Keysym, has_control: bool) -> DialogEvent {
        match key {
            Keysym::Escape => return DialogEvent::Cancel,
            Keysym::Tab => self.move_focus(true),
            Keysym::ISO_Left_Tab => self.move_focus(false),
            Keysym::Return | Keysym::KP_Enter => return self.enter_pressed(),
            Keysym::Up | Keysym::Down if self.focused_is_radio() => return self.move_radio(key == Keysym::Down),
            Keysym::Up | Keysym::Down if self.focused_is_choice() => return self.step_choice(key == Keysym::Down),
            Keysym::v if has_control => return DialogEvent::Paste,
            _ => return self.type_key(key, has_control),
        }
        DialogEvent::None
    }

    fn enter_pressed(&mut self) -> DialogEvent {
        let focused_button = self.model.focus.filter(|index| matches!(self.widget(*index), Widget::Button(_)));
        focused_button
            .or(self.default_button)
            .map_or(DialogEvent::None, DialogEvent::Activated)
    }

    fn focused_is_radio(&self) -> bool {
        self.model
            .focus
            .is_some_and(|index| matches!(self.widget(index), Widget::Radio { .. }))
    }

    fn focused_is_choice(&self) -> bool {
        self.model
            .focus
            .is_some_and(|index| matches!(self.widget(index), Widget::Choice { .. }))
    }

    fn step_choice(&mut self, forward: bool) -> DialogEvent {
        let Some(index) = self.model.focus else {
            return DialogEvent::None;
        };
        let current = self.selected(index);
        self.select(index, if forward { current + 1 } else { current.saturating_sub(1) });
        DialogEvent::Activated(index)
    }

    fn move_focus(&mut self, forward: bool) {
        let count = self.model.controls.len();
        let start = self.model.focus.unwrap_or(0);
        let offsets = 1..=count;
        let index_at = |offset: usize| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        };
        // A radio group is one stop, so only its chosen button takes focus.
        let is_stop = |index: &usize| match self.widget(*index) {
            Widget::Radio { is_on, .. } => *is_on,
            widget => widget.takes_focus(),
        };
        self.model.focus = offsets.map(index_at).find(is_stop).or(self.model.focus);
        if let Some(Widget::Text {
            is_all_selected, value, ..
        }) = self.model.focus.map(|index| &mut self.model.controls[index].widget)
        {
            *is_all_selected = !value.is_empty();
        }
    }

    fn move_radio(&mut self, forward: bool) -> DialogEvent {
        let Some(current) = self.model.focus else {
            return DialogEvent::None;
        };
        let is_radio = |index: &usize| matches!(self.widget(*index), Widget::Radio { .. });
        let first = (0..current).rev().take_while(is_radio).last().unwrap_or(current);
        let count = (first..self.model.controls.len()).take_while(is_radio).count();
        let step = if forward { 1 } else { count - 1 };
        let next = first + (current - first + step) % count;
        self.model.focus = Some(next);
        self.activate(next)
    }

    fn activate(&mut self, index: usize) -> DialogEvent {
        match &mut self.model.controls[index].widget {
            Widget::Check { is_on, .. } => *is_on = !*is_on,
            Widget::Radio { .. } => self.turn_on_radio(index),
            _ => {}
        }
        DialogEvent::Activated(index)
    }

    /// Turns on one radio button and turns off the others next to it.
    fn turn_on_radio(&mut self, index: usize) {
        let is_radio = |control: &Control| matches!(control.widget, Widget::Radio { .. });
        let first = self.model.controls[..index]
            .iter()
            .rposition(|control| !is_radio(control))
            .map_or(0, |before| before + 1);
        let group = self.model.controls[first..].iter_mut().take_while(|control| is_radio(control));
        for (offset, control) in group.enumerate() {
            if let Widget::Radio { is_on, .. } = &mut control.widget {
                *is_on = first + offset == index;
            }
        }
    }

    fn type_key(&mut self, key: Keysym, has_control: bool) -> DialogEvent {
        let Some(index) = self.model.focus else {
            return DialogEvent::None;
        };
        match &mut self.model.controls[index].widget {
            Widget::Text {
                value,
                cursor,
                is_all_selected,
                ..
            } => edit_text(value, cursor, is_all_selected, key, has_control),
            _ if key == Keysym::space => return self.activate(index),
            _ => {}
        }
        DialogEvent::None
    }

    pub fn insert_text(&mut self, text: &str) {
        if let Some(index) = self.model.focus
            && let Widget::Text {
                value,
                cursor,
                is_all_selected,
                ..
            } = &mut self.model.controls[index].widget
        {
            replace_selection(value, cursor, is_all_selected);
            let single_line: String = text.chars().filter(|character| !character.is_control()).collect();
            insert_at(value, cursor, &single_line);
        }
    }

    /// Paints the dialog if it changed. Returns whether it did.
    pub fn repaint(&mut self, painter: &Painter, scale: f64) -> bool {
        self.theme = painter.theme;
        self.rect.size = window_size(self.content_px, self.theme).into();
        let rect = self.rect;
        let origin = self.content_origin();
        let default_button = self.default_button;
        self.panel.show(painter, rect, scale, self.model.clone(), |canvas, model| {
            canvas.panel(rect, Edge::RaisedWindow);
            draw_title(canvas, painter, rect, model);
            for (index, control) in model.controls.iter().enumerate() {
                let area = Rect::new(control.rect.loc + origin, control.rect.size);
                let look = ControlLook {
                    has_focus: model.focus == Some(index) && model.is_active,
                    is_pressed: model.pressed == Some(Part::Control(index)),
                    is_default: default_button == Some(index),
                };
                draw_control(canvas, painter, &control.widget, area, look);
            }
        })
    }

    pub fn panel(&self) -> &Panel<impl PartialEq + use<K>> {
        &self.panel
    }
}

fn byte_index(value: &str, characters: usize) -> usize {
    value.char_indices().nth(characters).map_or(value.len(), |(index, _)| index)
}

fn insert_at(value: &mut String, cursor: &mut usize, text: &str) {
    let room = MAX_TEXT_CHARACTERS.saturating_sub(value.chars().count());
    let text: String = text.chars().take(room).collect();
    value.insert_str(byte_index(value, *cursor), &text);
    *cursor += text.chars().count();
}

fn replace_selection(value: &mut String, cursor: &mut usize, is_all_selected: &mut bool) -> bool {
    if !std::mem::take(is_all_selected) {
        return false;
    }
    value.clear();
    *cursor = 0;
    true
}

fn edit_text(value: &mut String, cursor: &mut usize, is_all_selected: &mut bool, key: Keysym, has_control: bool) {
    let length = value.chars().count();
    match key {
        Keysym::a if has_control => {
            *is_all_selected = !value.is_empty();
            return;
        }
        Keysym::u if has_control => {
            value.clear();
            *cursor = 0;
        }
        Keysym::BackSpace => {
            if !replace_selection(value, cursor, is_all_selected) && *cursor > 0 {
                *cursor -= 1;
                value.remove(byte_index(value, *cursor));
            }
        }
        Keysym::Delete => {
            if !replace_selection(value, cursor, is_all_selected) && *cursor < length {
                value.remove(byte_index(value, *cursor));
            }
        }
        Keysym::Left => *cursor = cursor.saturating_sub(1),
        Keysym::Right => *cursor = (*cursor + 1).min(length),
        Keysym::Home => *cursor = 0,
        Keysym::End => *cursor = length,
        _ if has_control => return,
        _ => {
            let Some(character) = key.key_char().filter(|character| !character.is_control()) else {
                return;
            };
            replace_selection(value, cursor, is_all_selected);
            insert_at(value, cursor, &character.to_string());
        }
    }
    *is_all_selected = false;
}

/// Returns the size of a dialog window with its borders and title bar.
fn window_size(content_px: (i32, i32), theme: Theme) -> (i32, i32) {
    let sizes = theme.metrics();
    (
        content_px.0 + 2 * sizes.border_px,
        content_px.1 + 2 * sizes.border_px + sizes.title_bar_px,
    )
}

fn draw_title(canvas: &mut Canvas, painter: &Painter, rect: Rect, model: &DialogModel) {
    let palette = canvas.palette;
    let layout = title_layout(rect, false, canvas.theme);
    let (background, text) = if model.is_active {
        (palette.active_title, palette.active_title_text)
    } else {
        (palette.inactive_title, palette.inactive_title_text)
    };
    let is_classic = canvas.theme.look == Look::Classic;
    if is_classic {
        canvas.fill(layout.bar, background);
    } else {
        draw_dialog_frame(canvas, rect, background);
    }
    let icon = painter
        .icons
        .built_in(model.icon, scaled(metrics::SMALL_ICON_PX, canvas.scale), text);
    canvas.bitmap(&icon, layout.icon.loc);
    let start = layout.icon.loc.x + layout.icon.size.w + 4;
    let label = Rect::new(
        (start, layout.bar.loc.y).into(),
        (layout.close.loc.x - start - 4, layout.bar.size.h).into(),
    );
    let style = TextStyle::new(text);
    canvas.text(&model.title, label, if is_classic { style.bold() } else { style });
    let state = ButtonState {
        is_pressed: model.pressed == Some(Part::Close),
        is_hovered: false,
        is_active: model.is_active,
    };
    let color = draw_title_button(canvas, layout.close, FramePart::Close, state, text);
    draw_cross(canvas, layout.close, i32::from(is_classic && state.is_pressed), color);
}

/// Colors the title bar and the borders of a dialog like those of a window.
fn draw_dialog_frame(canvas: &mut Canvas, rect: Rect, color: Color) {
    const WHITE: Color = Color(0xFFFFFF);
    let (sizes, corner_px) = (canvas.metrics, canvas.metrics.window_corner_px);
    canvas.round_fill(rect, corner_px, color);
    if canvas.theme.look == Look::Seven {
        let upper = Rect::new(rect.loc, (rect.size.w, sizes.title_bar_px / 2 + sizes.border_px).into());
        canvas.gradient(upper, corner_px, (WHITE, 85), (WHITE, 25));
    }
    if canvas.theme.look != Look::Eleven {
        let title = Point::from((sizes.border_px, sizes.border_px + sizes.title_bar_px));
        let inner = (rect.size.w - 2 * sizes.border_px, rect.size.h - title.y - sizes.border_px);
        canvas.fill(Rect::new(rect.loc + title, inner.into()), canvas.palette.face);
    }
    canvas.outline(rect, corner_px, canvas.palette.outline);
}

struct ControlLook {
    has_focus: bool,
    is_pressed: bool,
    is_default: bool,
}

fn draw_control(canvas: &mut Canvas, painter: &Painter, widget: &Widget, area: Rect, look: ControlLook) {
    let palette = canvas.palette;
    match widget {
        Widget::Label(text) => draw_paragraph(canvas, text, area),
        Widget::Icon(name) => {
            let icon = painter.icons.built_in(name, scaled(area.size.w, canvas.scale), palette.face_text);
            canvas.bitmap(&icon, area.loc);
        }
        Widget::Button(label) => {
            let mut face = area;
            let is_classic = canvas.theme.look == Look::Classic;
            if look.is_default && is_classic {
                canvas.fill(area, palette.edge_dark);
                face = inset(area, 1);
            }
            canvas.panel(face, if look.is_pressed { Edge::Pressed } else { Edge::Raised });
            let mut text = palette.face_text;
            if look.is_default && canvas.theme.look == Look::Eleven {
                canvas.round_fill(face, canvas.metrics.control_corner_px, palette.selection);
                text = palette.selection_text;
            } else if look.is_default && !is_classic {
                canvas.outline(face, canvas.metrics.control_corner_px, palette.selection);
            }
            let shift = i32::from(look.is_pressed);
            let text_area = Rect::new(area.loc + Point::from((shift, shift)), area.size);
            canvas.text(label, text_area, TextStyle::new(text).aligned(Align::Center));
            if look.has_focus && (is_classic || !look.is_default) {
                canvas.focus_rectangle(inset(area, 4), palette.face_text);
            }
        }
        Widget::Radio { label, is_on } => {
            let mark = mark_area(area);
            match canvas.theme.look {
                Look::Classic => {
                    draw_round_mark(canvas, mark);
                    if *is_on {
                        canvas.fill(inset(mark, 4), palette.field_text);
                    }
                }
                _ => {
                    const RADIUS_PX: i32 = CHECK_BOX_PX / 2;
                    let edge = if *is_on { palette.selection } else { palette.disabled_text };
                    canvas.round_fill(mark, RADIUS_PX, if *is_on { edge } else { palette.field });
                    canvas.outline(mark, RADIUS_PX, edge);
                    if *is_on {
                        canvas.round_fill(inset(mark, 4), RADIUS_PX - 4, palette.selection_text);
                    }
                }
            }
            draw_mark_label(canvas, label, area, look.has_focus);
        }
        Widget::Check { label, is_on } => {
            let mark = mark_area(area);
            let center = mark.loc + Point::from((CHECK_BOX_PX / 2, CHECK_BOX_PX / 2));
            let is_colored = *is_on && matches!(canvas.theme.look, Look::Ten | Look::Eleven);
            let corner_px = canvas.metrics.control_corner_px.min(3);
            if is_colored {
                canvas.round_fill(mark, corner_px, palette.selection);
            } else if canvas.theme.look == Look::Classic {
                canvas.fill(mark, palette.field);
                canvas.edge(mark, Edge::Sunken);
            } else {
                canvas.round_fill(mark, corner_px, palette.field);
                canvas.outline(mark, corner_px, palette.disabled_text);
            }
            if *is_on {
                canvas.check_mark(center, if is_colored { palette.selection_text } else { palette.field_text });
            }
            draw_mark_label(canvas, label, area, look.has_focus);
        }
        Widget::Text {
            value,
            cursor,
            is_secret,
            is_all_selected,
        } => {
            let shown = if *is_secret {
                HIDDEN_CHARACTER.repeat(value.chars().count())
            } else {
                value.clone()
            };
            draw_text_field(canvas, &shown, *cursor, *is_all_selected, area, look.has_focus);
        }
        Widget::Choice { options, selected } => {
            let is_classic = canvas.theme.look == Look::Classic;
            draw_field_box(canvas, area, look.has_focus);
            let button_width = area.size.h - 4;
            let button = Rect::new(
                (area.loc.x + area.size.w - button_width - 2, area.loc.y + 2).into(),
                (button_width, area.size.h - 4).into(),
            );
            let center = button.loc + Point::from((button_width / 2, button.size.h / 2));
            if is_classic {
                canvas.panel(button, Edge::Raised);
                canvas.arrow_vertical(center, false, palette.face_text);
            } else {
                canvas.chevron(center, true, palette.field_text);
            }
            let text = Rect::new(
                area.loc + Point::from((3, 3)),
                (area.size.w - button_width - 7, area.size.h - 6).into(),
            );
            let mut color = palette.field_text;
            if look.has_focus && is_classic {
                canvas.fill(text, palette.selection);
                color = palette.selection_text;
            }
            let label = Rect::new(text.loc + Point::from((3, 0)), (text.size.w - 4, text.size.h).into());
            canvas.text(options.get(*selected).map_or("", String::as_str), label, TextStyle::new(color));
        }
        Widget::Group(label) => {
            let frame = Rect::new(area.loc + Point::from((0, 8)), (area.size.w, area.size.h - 8).into());
            if canvas.theme.look == Look::Classic {
                canvas.edge(frame, Edge::ThinSunken);
                canvas.edge(inset(frame, 1), Edge::ThinRaised);
            } else {
                canvas.outline_faint(frame, canvas.metrics.control_corner_px, palette.outline, 130);
            }
            let width = canvas.text_width(label, Weight::Regular);
            let text = Rect::new(area.loc + Point::from((9, 0)), (width + 6, 16).into());
            canvas.fill(text, palette.face);
            canvas.text(label, text, TextStyle::new(palette.face_text).aligned(Align::Center));
        }
    }
}

/// Draws the empty box of a text field or a list of choices.
fn draw_field_box(canvas: &mut Canvas, area: Rect, has_focus: bool) {
    let palette = canvas.palette;
    if canvas.theme.look == Look::Classic {
        canvas.fill(area, palette.field);
        canvas.edge(area, Edge::Sunken);
        return;
    }
    let corner_px = canvas.metrics.control_corner_px;
    canvas.round_fill(area, corner_px, palette.field);
    let is_eleven = canvas.theme.look == Look::Eleven;
    let edge = if has_focus && !is_eleven {
        palette.selection
    } else {
        palette.outline
    };
    canvas.outline(area, corner_px, edge);
    if has_focus && is_eleven {
        let line = Rect::new(
            area.loc + Point::from((corner_px / 2, area.size.h - 2)),
            (area.size.w - corner_px, 2).into(),
        );
        canvas.fill(line, palette.selection);
    }
}

fn mark_area(area: Rect) -> Rect {
    Rect::new(
        (area.loc.x, area.loc.y + (area.size.h - CHECK_BOX_PX) / 2).into(),
        (CHECK_BOX_PX, CHECK_BOX_PX).into(),
    )
}

/// Draws the sunken circle of a radio button row by row.
fn draw_round_mark(canvas: &mut Canvas, area: Rect) {
    const ROW_INSETS_PX: [i32; CHECK_BOX_PX as usize] = [4, 2, 1, 1, 0, 0, 0, 0, 0, 1, 1, 2, 4];
    let palette = canvas.palette;
    for (row, margin) in ROW_INSETS_PX.into_iter().enumerate() {
        let y = area.loc.y + row as i32;
        let is_upper = row < ROW_INSETS_PX.len() / 2;
        let left = area.loc.x + margin;
        let width = area.size.w - 2 * margin;
        let edge = if is_upper { palette.edge_shadow } else { palette.edge_highlight };
        canvas.fill(Rect::new((left, y).into(), (width, 1).into()), edge);
        canvas.fill(Rect::new((left, y).into(), (1, 1).into()), palette.edge_shadow);
        canvas.fill(Rect::new((left + width - 1, y).into(), (1, 1).into()), palette.edge_highlight);
        if row > 0 && row < ROW_INSETS_PX.len() - 1 {
            let inner = if margin == 0 { 1 } else { 2 };
            canvas.fill(Rect::new((left + inner, y).into(), (width - 2 * inner, 1).into()), palette.field);
        }
    }
}

fn draw_mark_label(canvas: &mut Canvas, label: &str, area: Rect, has_focus: bool) {
    let color = canvas.palette.face_text;
    let start = area.loc.x + CHECK_BOX_PX + 6;
    let width = canvas.text_width(label, Weight::Regular).min(area.size.w - CHECK_BOX_PX - 6);
    let text = Rect::new((start, area.loc.y).into(), (width + 1, area.size.h).into());
    canvas.text(label, text, TextStyle::new(color));
    if has_focus {
        canvas.focus_rectangle(
            Rect::new((start - 2, area.loc.y + 1).into(), (width + 4, area.size.h - 2).into()),
            color,
        );
    }
}

fn draw_paragraph(canvas: &mut Canvas, text: &str, area: Rect) {
    const LINE_PX: i32 = 17;
    let color = canvas.palette.face_text;
    let max_width = area.size.w as f32 * canvas.scale as f32;
    let lines = canvas.fonts.wrap(text, Weight::Regular, canvas.font_px(), max_width);
    for (index, line) in lines.iter().enumerate() {
        let y = area.loc.y + index as i32 * LINE_PX;
        canvas.text(
            line,
            Rect::new((area.loc.x, y).into(), (area.size.w, LINE_PX).into()),
            TextStyle::new(color),
        );
    }
}

fn draw_text_field(canvas: &mut Canvas, shown: &str, cursor: usize, is_all_selected: bool, area: Rect, has_focus: bool) {
    let palette = canvas.palette;
    draw_field_box(canvas, area, has_focus);
    let room = area.size.w - 2 * FIELD_PADDING_PX;
    // Text that is too long scrolls so the cursor stays visible.
    let before_cursor: Vec<char> = shown.chars().take(cursor).collect();
    let mut first = 0;
    let width_from = |canvas: &Canvas, first: usize| canvas.text_width(&before_cursor[first..].iter().collect::<String>(), Weight::Regular);
    while first < before_cursor.len() && width_from(canvas, first) > room - 2 {
        first += 1;
    }
    let visible: String = shown.chars().skip(first).collect();
    let line = Rect::new(
        (area.loc.x + FIELD_PADDING_PX, area.loc.y + 3).into(),
        (room, area.size.h - 6).into(),
    );
    if is_all_selected && has_focus {
        let width = canvas.text_width(&visible, Weight::Regular).min(room);
        canvas.fill(Rect::new(line.loc, (width, line.size.h).into()), palette.selection);
        canvas.text(&visible, line, TextStyle::new(palette.selection_text));
        return;
    }
    canvas.text(&visible, line, TextStyle::new(palette.field_text));
    if has_focus {
        let x = line.loc.x + width_from(canvas, first);
        canvas.fill(
            Rect::new((x, line.loc.y + 2).into(), (1, line.size.h - 4).into()),
            palette.field_text,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(controls: Vec<Control>) -> Dialog<()> {
        Dialog::new(
            (),
            "Test",
            "run",
            (300, 100),
            controls,
            Rect::from_size((800, 600).into()),
            Theme::default(),
        )
    }

    fn radio(is_on: bool) -> Control {
        Control::new(
            Widget::Radio {
                label: "Choice".into(),
                is_on,
            },
            (0, 0),
            (100, 20),
        )
    }

    #[test]
    fn typing_replaces_selected_text() {
        let mut dialog = dialog(vec![Control::new(Widget::text("old"), (0, 0), (100, 24))]);
        dialog.key_pressed(Keysym::n, false);
        dialog.key_pressed(Keysym::eacute, false);
        dialog.key_pressed(Keysym::Left, false);
        dialog.key_pressed(Keysym::BackSpace, false);
        assert_eq!(dialog.text(0), "é");
    }

    #[test]
    fn pasted_text_stays_on_one_line() {
        let mut dialog = dialog(vec![Control::new(Widget::text(""), (0, 0), (100, 24))]);
        dialog.insert_text("rm\n-x\u{7}");
        assert_eq!(dialog.text(0), "rm-x");
    }

    #[test]
    fn one_radio_button_is_on_at_a_time() {
        let mut dialog = dialog(vec![radio(true), radio(false), radio(false)]);
        assert_eq!(dialog.key_pressed(Keysym::Down, false), DialogEvent::Activated(1));
        assert_eq!([0, 1, 2].map(|index| dialog.is_on(index)), [false, true, false]);
        dialog.key_pressed(Keysym::Up, false);
        assert_eq!(dialog.key_pressed(Keysym::Up, false), DialogEvent::Activated(2));
    }

    #[test]
    fn enter_presses_the_default_button() {
        let button = |label: &str| Control::new(Widget::Button(label.into()), (0, 40), (80, 24));
        let mut dialog = dialog(vec![
            Control::new(Widget::text(""), (0, 0), (100, 24)),
            button("OK"),
            button("Cancel"),
        ]);
        assert_eq!(dialog.key_pressed(Keysym::Return, false), DialogEvent::Activated(1));
        dialog.key_pressed(Keysym::Tab, false);
        dialog.key_pressed(Keysym::Tab, false);
        assert_eq!(dialog.key_pressed(Keysym::Return, false), DialogEvent::Activated(2));
    }

    #[test]
    fn letting_go_outside_a_button_does_nothing() {
        let mut dialog = dialog(vec![Control::new(Widget::Button("OK".into()), (0, 0), (80, 24))]);
        let inside = dialog.control_rect(0).loc.to_f64() + Point::from((5.0, 5.0));
        dialog.pointer_pressed(inside);
        dialog.pointer_moved((0.0, 0.0).into());
        assert_eq!(dialog.pointer_released(), DialogEvent::None);
    }
}
