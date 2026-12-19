//! A drawn rectangle that is only painted again when what it shows changes.

use std::rc::Rc;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportMem, Renderer,
            element::{
                Kind,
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
    theme::Theme,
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
        Self {
            fonts: Rc::new(Fonts::load()),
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

/// The model describes what is visible. Equal models look the same.
pub struct Panel<M> {
    content: Option<Content<M>>,
}

impl<M> Default for Panel<M> {
    fn default() -> Self {
        Self { content: None }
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
