//! Puts together what each screen shows, from front to back.

use std::{collections::HashMap, time::Duration};

use smithay::{
    backend::renderer::{
        Color32F, ImportAll, ImportMem, Renderer,
        element::{
            AsRenderElements, Kind, RenderElementStates, default_primary_scanout_output_compare,
            memory::MemoryRenderBufferRenderElement,
            solid::{SolidColorBuffer, SolidColorRenderElement},
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        },
    },
    desktop::{
        LayerSurface, PopupManager, Window, layer_map_for_output,
        utils::{
            OutputPresentationFeedback, send_frames_surface_tree, surface_presentation_feedback_flags_from_states,
            surface_primary_scanout_output, take_presentation_feedback_surface_tree, update_surface_primary_scanout_output,
            with_surfaces_surface_tree,
        },
    },
    input::pointer::{CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    reexports::wayland_server::{Client, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    render_elements,
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale},
    wayland::{
        compositor::{CompositorHandler, with_states},
        fifo::FifoBarrierCachedState,
        fractional_scale::with_fractional_scale,
        shell::wlr_layer::Layer,
    },
};

use crate::{
    shell::Wallpaper,
    state::Rwm,
    ui::{canvas::Rect, panel::Panel, theme::Color},
    windows::Placement,
};

/// Programs that are covered or off screen still get a chance to draw this often.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

render_elements! {
    pub ScreenElement<R> where R: ImportAll + ImportMem;
    Surface = WaylandSurfaceRenderElement<R>,
    Panel = MemoryRenderBufferRenderElement<R>,
    Solid = SolidColorRenderElement,
}

pub fn to_color32f(color: Color) -> Color32F {
    let channel = |value: u8| f32::from(value) / f32::from(u8::MAX);
    Color32F::new(channel(color.red()), channel(color.green()), channel(color.blue()), 1.0)
}

/// Collects the elements of one screen.
struct Scene<'a, R: Renderer + ImportAll + ImportMem> {
    renderer: &'a mut R,
    screen: Rect,
    scale: f64,
    elements: Vec<ScreenElement<R>>,
}

impl<R> Scene<'_, R>
where
    R: Renderer + ImportAll + ImportMem,
    R::TextureId: Clone + Send + 'static,
{
    fn position(&self, point: Point<i32, Logical>) -> Point<i32, Physical> {
        (point - self.screen.loc).to_f64().to_physical(self.scale).to_i32_round()
    }

    fn add_panel<M: PartialEq>(&mut self, panel: &Panel<M>) {
        self.elements
            .extend(panel.element(self.renderer, self.screen, self.scale).map(ScreenElement::from));
    }

    fn add_wallpaper(&mut self, wallpaper: &Wallpaper) {
        let (width, height) = wallpaper.size_px;
        let source = Rectangle::from_size((f64::from(width), f64::from(height)).into());
        let size = Some(self.screen.size);
        let origin = Point::default();
        let element = MemoryRenderBufferRenderElement::from_buffer(
            self.renderer,
            origin,
            &wallpaper.buffer,
            None,
            Some(source),
            size,
            Kind::Unspecified,
        );
        self.elements.extend(element.ok().map(ScreenElement::from));
    }

    fn add_surface(&mut self, surface: &WlSurface, position: Point<i32, Physical>, kind: Kind) {
        self.elements.extend(render_elements_from_surface_tree::<_, ScreenElement<R>>(
            self.renderer,
            surface,
            position,
            self.scale,
            1.0,
            kind,
        ));
    }

    fn add_window(&mut self, window: &Window, content: Point<i32, Logical>) {
        let position = self.position(content - window.geometry().loc);
        let scale = Scale::from(self.scale);
        self.elements.extend(AsRenderElements::<R>::render_elements::<ScreenElement<R>>(
            window,
            self.renderer,
            position,
            scale,
            1.0,
        ));
    }

    fn add_layer(&mut self, output: &Output, layer: Layer) {
        let layers = layer_map_for_output(output);
        for surface in layers.layers_on(layer).rev() {
            if let Some(area) = layers.layer_geometry(surface) {
                let position = area.loc.to_f64().to_physical(self.scale).to_i32_round();
                let scale = Scale::from(self.scale);
                self.elements.extend(AsRenderElements::<R>::render_elements::<ScreenElement<R>>(
                    surface,
                    self.renderer,
                    position,
                    scale,
                    1.0,
                ));
            }
        }
    }

    fn add_outline(&mut self, lines: &[(SolidColorBuffer, Point<i32, Logical>)]) {
        for (line, position) in lines {
            let position = self.position(*position);
            self.elements
                .push(SolidColorRenderElement::from_buffer(line, position, self.scale, 1.0, Kind::Unspecified).into());
        }
    }
}

impl Rwm {
    /// Returns everything visible on a screen and the color behind it.
    pub fn screen_elements<R>(&mut self, renderer: &mut R, output: &Output, with_cursor: bool) -> (Vec<ScreenElement<R>>, Color32F)
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        let screen = self.space.output_geometry(output).unwrap_or_default();
        let scale = output.current_scale().fractional_scale();
        let mut scene = Scene {
            renderer,
            screen,
            scale,
            elements: Vec::new(),
        };
        if with_cursor {
            self.add_cursor(&mut scene);
        }
        if self.lock.is_locked() {
            if let Some(surface) = self.lock.surface(output) {
                scene.add_surface(surface, Point::default(), Kind::Unspecified);
            }
            return (scene.elements, Color32F::BLACK);
        }

        self.add_drag_icon(&mut scene);
        self.add_overlays(&mut scene);
        scene.add_layer(output, Layer::Overlay);
        let has_fullscreen = self.has_fullscreen_window(output);
        if !has_fullscreen {
            if let Some(taskbar) = self.shell.taskbars.get(&output.name()) {
                scene.add_panel(taskbar.panel());
            }
            scene.add_layer(output, Layer::Top);
        }
        for dialog in self.shell.dialogs.iter().rev() {
            scene.add_panel(dialog.panel());
        }
        scene.add_outline(&self.shell.snap_outline);
        if !self.shell.is_peeking {
            self.add_windows(&mut scene);
        }
        scene.add_layer(output, Layer::Bottom);
        for icon in self.shell.desktop.panels() {
            scene.add_panel(icon);
        }
        if let Some(wallpaper) = self.shell.wallpapers.get(&output.name()) {
            scene.add_wallpaper(wallpaper);
        }
        scene.add_layer(output, Layer::Background);
        (scene.elements, to_color32f(self.shell.painter.theme.palette().desktop))
    }

    fn add_overlays<R>(&self, scene: &mut Scene<'_, R>)
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        scene.add_panel(&self.shell.level.panel);
        scene.add_panel(&self.shell.tooltip.panel);
        for level in self.shell.menu.iter().flat_map(|open| open.menu.panels()) {
            scene.add_panel(level);
        }
        if let Some(start) = &self.shell.start {
            scene.add_panel(start.panel());
        }
        if let Some(flyout) = &self.shell.flyout {
            scene.add_panel(flyout.panel());
        }
        if let Some(switcher) = &self.shell.switcher {
            scene.add_panel(switcher.panel());
        }
        for notification in &self.shell.notifications {
            scene.add_panel(&notification.content.panel);
        }
    }

    fn add_windows<R>(&self, scene: &mut Scene<'_, R>)
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        for window in self.space.elements().rev() {
            let Some(position) = self.space.element_location(window) else {
                continue;
            };
            scene.add_window(window, position);
            if let Some(managed) = self.windows.by_window(window).filter(|managed| managed.has_frame()) {
                let strips = managed.frame.elements(scene.renderer, scene.screen, scene.scale);
                scene.elements.extend(strips.into_iter().map(ScreenElement::from));
            }
        }
    }

    fn add_cursor<R>(&mut self, scene: &mut Scene<'_, R>)
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        let pointer = self.pointer.current_location();
        if !scene.screen.to_f64().contains(pointer) {
            return;
        }
        if matches!(&self.cursors.status, CursorImageStatus::Surface(surface) if !surface.alive()) {
            self.cursors.status = CursorImageStatus::default_named();
        }
        let status = match self.cursors.desktop_icon {
            Some(icon) => CursorImageStatus::Named(icon),
            None => self.cursors.status.clone(),
        };
        let position = (pointer - scene.screen.loc.to_f64()).to_physical(scene.scale);
        match status {
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Surface(surface) => {
                let hotspot = with_states(&surface, |states| {
                    states
                        .data_map
                        .get::<CursorImageSurfaceData>()
                        .map(|attributes| attributes.lock().unwrap().hotspot)
                        .unwrap_or_default()
                });
                let corner = position - hotspot.to_f64().to_physical(scene.scale);
                scene.add_surface(&surface, corner.to_i32_round(), Kind::Cursor);
            }
            CursorImageStatus::Named(icon) => {
                let picture = self.cursors.picture(icon, scene.scale, &self.shell.painter.icons);
                let corner = position.to_i32_round::<i32>() - picture.hotspot;
                // The picture already has the right number of pixels, so its size is divided by the scale.
                let pixels = (picture.image.width as i32, picture.image.height as i32);
                let size = Point::<i32, Physical>::from(pixels)
                    .to_f64()
                    .to_logical(scene.scale)
                    .to_i32_round::<i32>();
                let source = Rectangle::from_size((f64::from(pixels.0), f64::from(pixels.1)).into());
                let element = MemoryRenderBufferRenderElement::from_buffer(
                    scene.renderer,
                    corner.to_f64(),
                    &picture.buffer,
                    None,
                    Some(source),
                    Some((size.x, size.y).into()),
                    Kind::Cursor,
                );
                scene.elements.extend(element.ok().map(ScreenElement::from));
            }
        }
    }

    fn add_drag_icon<R>(&self, scene: &mut Scene<'_, R>)
    where
        R: Renderer + ImportAll + ImportMem,
        R::TextureId: Clone + Send + 'static,
    {
        if let Some(icon) = self.dnd_icon.as_ref().filter(|icon| icon.surface.alive()) {
            let position = scene.position(self.pointer.current_location().to_i32_round() + icon.offset);
            scene.add_surface(&icon.surface, position, Kind::Unspecified);
        }
    }

    /// Returns whether the window in front on a screen covers all of it.
    pub fn has_fullscreen_window(&self, output: &Output) -> bool {
        let mut windows = self
            .space
            .elements_for_output(output)
            .rev()
            .filter_map(|window| self.windows.by_window(window));
        windows.next().is_some_and(|managed| managed.placement == Placement::Fullscreen)
    }

    fn visible_surface_roots(&self, output: &Output) -> Vec<WlSurface> {
        let mut roots = Vec::new();
        for layer in layer_map_for_output(output).layers() {
            roots.push(layer.wl_surface().clone());
        }
        if let CursorImageStatus::Surface(surface) = &self.cursors.status {
            roots.push(surface.clone());
        }
        roots.extend(self.dnd_icon.as_ref().map(|icon| icon.surface.clone()));
        roots.extend(self.lock.surface(output).cloned());
        roots
    }

    /// Tells programs that their pictures were shown so they can draw the next ones.
    pub fn output_drawn(&mut self, output: &Output, states: &RenderElementStates) {
        let time = self.now();
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        let roots = self.visible_surface_roots(output);
        #[expect(clippy::mutable_key_type, reason = "the identity of a client never changes")]
        let mut waiting_clients: HashMap<ClientId, Client> = HashMap::new();
        let mut update = |surface: &WlSurface, data: &smithay::wayland::compositor::SurfaceData| {
            let shown_on =
                update_surface_primary_scanout_output(surface, output, data, None, states, default_primary_scanout_output_compare);
            if let Some(shown_on) = &shown_on {
                with_fractional_scale(data, |scale| scale.set_preferred_scale(shown_on.current_scale().fractional_scale()));
            }
            if shown_on.is_none_or(|shown_on| shown_on == *output)
                && let Some(barrier) = data.cached_state.get::<FifoBarrierCachedState>().current().barrier.take()
            {
                barrier.signal();
                waiting_clients.extend(surface.client().map(|client| (client.id(), client)));
            }
        };
        for window in &windows {
            window.with_surfaces(&mut update);
        }
        for root in &roots {
            with_surfaces_surface_tree(root, &mut update);
            for (popup, _) in PopupManager::popups_for_surface(root) {
                with_surfaces_surface_tree(popup.wl_surface(), &mut update);
            }
        }

        for window in self.space.elements_for_output(output) {
            window.send_frame(output, time, Some(HIDDEN_FRAME_INTERVAL), surface_primary_scanout_output);
        }
        for root in &roots {
            send_frames_surface_tree(root, output, time, Some(HIDDEN_FRAME_INTERVAL), surface_primary_scanout_output);
            for (popup, _) in PopupManager::popups_for_surface(root) {
                send_frames_surface_tree(
                    popup.wl_surface(),
                    output,
                    time,
                    Some(HIDDEN_FRAME_INTERVAL),
                    surface_primary_scanout_output,
                );
            }
        }

        let display = self.display.clone();
        for client in waiting_clients.into_values() {
            self.client_compositor_state(&client).blocker_cleared(self, &display);
        }
        if self.lock.output_drawn(output) {
            self.services.allow_sleep();
        }
    }

    /// Collects the programs that want to know when their picture reached the screen.
    pub fn presentation_feedback(&self, output: &Output, states: &RenderElementStates) -> OutputPresentationFeedback {
        let mut feedback = OutputPresentationFeedback::new(output);
        for window in self.space.elements_for_output(output) {
            window.take_presentation_feedback(&mut feedback, surface_primary_scanout_output, |surface, _| {
                surface_presentation_feedback_flags_from_states(surface, None, states)
            });
        }
        let layers: Vec<LayerSurface> = layer_map_for_output(output).layers().cloned().collect();
        for layer in layers {
            take_presentation_feedback_surface_tree(layer.wl_surface(), &mut feedback, surface_primary_scanout_output, |surface, _| {
                surface_presentation_feedback_flags_from_states(surface, None, states)
            });
        }
        feedback
    }
}
