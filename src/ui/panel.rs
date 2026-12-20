//! A drawn rectangle that is only painted again when what it shows changes.

use std::rc::Rc;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportMem, Renderer,
            element::{
                Id, Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
        },
    },
    utils::{Logical, Point, Rectangle, Size, Transform},
};

use super::{
    canvas::{Canvas, Rect},
    icons::Icons,
    taskbar::TaskbarSide,
    text::Fonts,
    theme::{Look, Shadow, Theme},
};

/// Everything needed to paint a panel.
#[derive(Clone)]
pub struct Painter {
    pub fonts: Rc<Fonts>,
    pub icons: Rc<Icons>,
    pub theme: Theme,
    pub taskbar_side: TaskbarSide,
}

impl Painter {
    pub fn new(theme: Theme, taskbar_side: TaskbarSide) -> Self {
        let icons = Icons::default();
        icons.set_theme(theme.kind);
        let fonts = Fonts::load();
        fonts.set_modern(theme.look != Look::Classic);
        Self {
            fonts: Rc::new(fonts),
            icons: Rc::new(icons),
            theme,
            taskbar_side,
        }
    }

    /// Returns a small canvas for measuring text.
    pub fn measure(&self, scale: f64) -> Canvas {
        Canvas::new(Rect::from_size((1, 1).into()), scale, self.fonts.clone(), self.theme)
    }
}

struct Content<M> {
    model: M,
    theme: Theme,
    scale: f64,
    rect: Rect,
    buffer: MemoryRenderBuffer,
}

/// What a panel is, which decides its shadow and whether what is behind it is blurred.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    #[default]
    Plain,
    Taskbar,
    Menu,
    Flyout,
    Window,
    /// Glass over the whole screen.
    Screen,
}

/// The model describes what is visible. Equal models look the same.
pub struct Panel<M> {
    content: Option<Content<M>>,
    surface: Surface,
    /// Tells the graphics card which blur and shadow belong to this panel.
    ids: [Id; 2],
}

impl<M> Default for Panel<M> {
    fn default() -> Self {
        Self::new(Surface::Plain)
    }
}

impl<M> Panel<M> {
    pub fn new(surface: Surface) -> Self {
        Self {
            content: None,
            surface,
            ids: [Id::new(), Id::new()],
        }
    }

    pub fn is_shown(&self) -> bool {
        self.content.is_some()
    }

    /// Returns the identifier and corner size of the blur behind the panel.
    pub fn blur(&self) -> Option<(Id, i32)> {
        let metrics = self.content.as_ref()?.theme.metrics();
        let opacity = match self.surface {
            Surface::Plain | Surface::Window => u8::MAX,
            Surface::Screen => 0,
            Surface::Taskbar => metrics.taskbar_opacity,
            Surface::Menu => metrics.menu_opacity,
            Surface::Flyout => metrics.flyout_opacity,
        };
        (opacity < u8::MAX).then(|| (self.ids[0].clone(), self.corner_px()))
    }

    /// Returns the identifier, shape and corner size of the shadow around the panel.
    pub fn shadow(&self) -> Option<(Id, Shadow, i32)> {
        let metrics = self.content.as_ref()?.theme.metrics();
        let shadow = match self.surface {
            Surface::Plain | Surface::Taskbar | Surface::Screen => None,
            Surface::Menu | Surface::Flyout => metrics.menu_shadow,
            Surface::Window => metrics.window_shadow,
        };
        shadow.map(|shadow| (self.ids[1].clone(), shadow, self.corner_px()))
    }

    fn corner_px(&self) -> i32 {
        let metrics = self.content.as_ref().map(|content| content.theme.metrics());
        metrics.map_or(0, |metrics| match self.surface {
            Surface::Plain | Surface::Taskbar | Surface::Screen => 0,
            Surface::Menu | Surface::Flyout => metrics.menu_corner_px,
            Surface::Window => metrics.window_corner_px,
        })
    }
}

impl<M: PartialEq> Panel<M> {
    /// Places the panel and paints it if needed. Returns whether anything on screen changed.
    pub fn show(&mut self, painter: &Painter, rect: Rect, scale: f64, model: M, draw: impl FnOnce(&mut Canvas, &M)) -> bool {
        if let Some(content) = &mut self.content
            && content.model == model
            && content.theme == painter.theme
            && content.scale == scale
            && content.rect.size == rect.size
        {
            let moved = content.rect.loc != rect.loc;
            content.rect = rect;
            return moved;
        }
        let mut canvas = Canvas::new(rect, scale, painter.fonts.clone(), painter.theme);
        draw(&mut canvas, &model);
        let size = canvas.size();
        let is_opaque = canvas.pixels().iter().all(|pixel| pixel >> 24 == 0xFF);
        let opaque_area = is_opaque.then(|| vec![Rectangle::from_size((size.w, size.h).into())]);
        let buffer = MemoryRenderBuffer::from_slice(
            &canvas.bytes(),
            Fourcc::Argb8888,
            (size.w, size.h),
            1,
            Transform::Normal,
            opaque_area,
        );
        self.content = Some(Content {
            model,
            theme: painter.theme,
            scale,
            rect,
            buffer,
        });
        true
    }

    /// Returns whether the panel was visible.
    pub fn hide(&mut self) -> bool {
        self.content.take().is_some()
    }

    pub fn rect(&self) -> Option<Rect> {
        self.content.as_ref().map(|content| content.rect)
    }

    /// Returns what to draw on an output that starts at the given desktop position.
    pub fn element<R>(&self, renderer: &mut R, output: Rect, output_scale: f64) -> Option<MemoryRenderBufferRenderElement<R>>
    where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        let content = self.content.as_ref()?;
        content.rect.intersection(output)?;
        let position: Point<i32, Logical> = content.rect.loc - output.loc;
        let location = position.to_f64().to_physical(output_scale).to_i32_round::<i32>().to_f64();
        let pixels = Size::<f64, Logical>::from((
            f64::from((f64::from(content.rect.size.w) * content.scale).round() as i32),
            f64::from((f64::from(content.rect.size.h) * content.scale).round() as i32),
        ));
        let source = Rectangle::from_size(pixels);
        let size = Some(content.rect.size);
        MemoryRenderBufferRenderElement::from_buffer(renderer, location, &content.buffer, None, Some(source), size, Kind::Unspecified).ok()
    }
}
