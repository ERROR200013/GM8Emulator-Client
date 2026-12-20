use super::{
    keybinds::{Binding, Keybindings},
    overlay::{collect_viewports, RoomViewport},
};
use crate::{
    game::{Game, GetAsset, Renderer},
    render::atlas::AtlasRef,
    types::Colour,
};

#[derive(Default)]
pub(super) struct RoomCamera {
    room: Option<i32>,
    center: [f64; 2],
    zoom: f64,
    dragging: bool,
}

impl RoomCamera {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn update(
        &mut self,
        game: &Game,
        ui: &imgui::Ui,
        keys: &Keybindings,
        origin: [f32; 2],
        size: [f32; 2],
    ) -> Option<RoomViewport> {
        use Binding::*;
        if self.room != Some(game.room.id) {
            self.reset();
        }
        let io = ui.io();
        let key = |binding| !io.want_text_input && keys.keybind_pressed(binding, ui);
        let held = |binding| (!io.want_text_input && keys.keybind_down(binding, ui)) as i32;
        let mouse = [io.mouse_pos[0] - origin[0], io.mouse_pos[1] - origin[1]];
        let hover = ui.is_window_hovered() && (0..2).all(|i| mouse[i] >= 0.0 && mouse[i] < size[i]);
        if key(CameraReset) || (hover && ui.is_mouse_double_clicked(imgui::MouseButton::Middle)) {
            self.reset();
            return None;
        }
        if hover && ui.is_mouse_clicked(imgui::MouseButton::Middle) {
            self.dragging = true;
        }
        self.dragging &= ui.is_mouse_down(imgui::MouseButton::Middle);
        let wheel = if hover { io.mouse_wheel } else { 0.0 };
        let zoom_step = f64::from(wheel) + f64::from(key(CameraZoomIn) as i32 - key(CameraZoomOut) as i32);
        let pan = [held(CameraRight) - held(CameraLeft), held(CameraDown) - held(CameraUp)];
        let fit = key(CameraFit);
        let room = [f64::from(game.room.width.max(1)), f64::from(game.room.height.max(1))];
        let screen = size.map(|v| f64::from(v.max(1.0)));
        let fit_zoom = (screen[0] / room[0]).min(screen[1] / room[1]).min(1.0);
        let min_zoom = fit_zoom.min(0.25);
        if self.room.is_none() {
            if !fit && zoom_step == 0.0 && pan == [0, 0] && !self.dragging {
                return None;
            }
            let view = collect_viewports(game)[0];
            self.room = Some(game.room.id);
            self.center = [view.src_x + view.src_w * 0.5, view.src_y + view.src_h * 0.5];
            self.zoom = (screen[0] / view.src_w).clamp(min_zoom, 8.0);
        }
        if fit {
            self.zoom = fit_zoom;
            self.center = room.map(|v| v * 0.5);
        }
        let prev = self.zoom;
        self.zoom = (prev * 1.25_f64.powf(zoom_step)).clamp(min_zoom, 8.0);
        for i in 0..2 {
            if wheel != 0.0 {
                self.center[i] += (f64::from(mouse[i]) - screen[i] / 2.0) * (1.0 / prev - 1.0 / self.zoom);
            }
            let drag = if self.dragging { f64::from(io.mouse_delta[i]) } else { 0.0 };
            self.center[i] += (f64::from(pan[i]) * f64::from(io.delta_time.min(0.08)) * 640.0 - drag) / self.zoom;
        }
        Some(self.viewport(room, screen, [game.unscaled_width.max(1) as f64, game.unscaled_height.max(1) as f64]))
    }

    fn viewport(&mut self, room: [f64; 2], screen: [f64; 2], fb: [f64; 2]) -> RoomViewport {
        let mut extent = [0.0; 2];
        let mut port = [0.0; 2];
        for i in 0..2 {
            extent[i] = (screen[i] / self.zoom).round().clamp(1.0, room[i]);
            self.center[i] = self.center[i].clamp(extent[i] / 2.0, room[i] - extent[i] / 2.0);
            port[i] = (extent[i] * self.zoom / screen[i]).min(1.0) * fb[i];
        }
        RoomViewport {
            src_x: (self.center[0] - extent[0] / 2.0).round(),
            src_y: (self.center[1] - extent[1] / 2.0).round(),
            src_w: extent[0],
            src_h: extent[1],
            angle_deg: 0.0,
            port_x: (fb[0] - port[0]) / 2.0,
            port_y: (fb[1] - port[1]) / 2.0,
            port_w: port[0],
            port_h: port[1],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intro_room_fits_and_picking_uses_room_coordinates() {
        let mut cam = RoomCamera { center: [1200.0, 304.0], zoom: 1.0 / 3.0, ..Default::default() };
        let fb = [800.0, 608.0];
        let v = cam.viewport([2400.0, 608.0], fb, fb);
        assert_eq!([v.src_x, v.src_y, v.src_w, v.src_h], [0.0, 0.0, 2400.0, 608.0]);
        assert!(v.screen_to_room(20.0, 20.0, [0.0; 2], 1.0, 1.0).is_none());
        for (x, y) in [(688.0, 218.0), (2360.0, 438.0)] {
            let p = v.room_to_screen(x, y, [32.0, 48.0], 1.0, 1.0);
            let (rx, ry) = v.screen_to_room(p[0], p[1], [32.0, 48.0], 1.0, 1.0).unwrap();
            assert_eq!((rx.round(), ry.round()), (x, y));
        }
        cam.center = [5000.0, -50.0];
        cam.zoom = 2.0;
        let v = cam.viewport([2400.0, 608.0], fb, fb);
        assert_eq!([v.src_x, v.src_y, v.src_w, v.src_h], [2000.0, 0.0, 400.0, 304.0]);
    }
}

enum Image {
    Sprite(f64),
    Tile([f64; 4]),
    Background(bool, bool),
}

struct Item {
    depth: f64,
    atlas: AtlasRef,
    image: Image,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
    blend: i32,
    alpha: f64,
}

// The UI callback owns a read-only draw list. Never run a game's Draw event
// a second time or move a live GM8 view when inspecting the room.
pub(super) struct Scene {
    items: Vec<Item>,
    colour: Colour,
    view: RoomViewport,
    port: [i32; 4],
}

impl Scene {
    pub(super) fn capture(game: &Game, view: RoomViewport, origin: [f32; 2], size: [f32; 2]) -> Self {
        let mut items = Vec::new();
        for bg in &game.room.backgrounds {
            if !bg.visible
                || !(if bg.is_foreground {
                    game.render_filter.show_foregrounds
                } else {
                    game.render_filter.show_backgrounds
                })
            {
                continue;
            }
            if let Some(atlas) = game.assets.backgrounds.get_asset(bg.background_id).and_then(|b| b.atlas_ref) {
                items.push(Item {
                    depth: if bg.is_foreground { f64::NEG_INFINITY } else { f64::INFINITY },
                    atlas,
                    image: Image::Background(bg.tile_horizontal, bg.tile_vertical),
                    x: bg.x_offset.into(),
                    y: bg.y_offset.into(),
                    sx: bg.xscale.into(),
                    sy: bg.yscale.into(),
                    blend: bg.blend,
                    alpha: bg.alpha.into(),
                });
            }
        }
        if game.render_filter.show_tiles {
            let mut it = game.room.tile_list.iter_by_drawing();
            while let Some(idx) = it.next(&game.room.tile_list) {
                let t = game.room.tile_list.get(idx);
                if !t.visible.get() {
                    continue;
                }
                if let Some(atlas) =
                    game.assets.backgrounds.get_asset(t.background_index.get()).and_then(|b| b.atlas_ref)
                {
                    items.push(Item {
                        depth: t.depth.get().into_inner(),
                        atlas,
                        image: Image::Tile([
                            t.tile_x.get().into(),
                            t.tile_y.get().into(),
                            t.width.get().into(),
                            t.height.get().into(),
                        ]),
                        x: t.x.get().into(),
                        y: t.y.get().into(),
                        sx: t.xscale.get().into(),
                        sy: t.yscale.get().into(),
                        blend: t.blend.get(),
                        alpha: t.alpha.get().into(),
                    });
                }
            }
        }
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(idx) = it.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(idx);
            if !inst.visible.get() {
                continue;
            }
            let Some(sprite) = game.assets.sprites.get_asset(inst.sprite_index.get()) else { continue };
            let Some(atlas) = sprite.get_atlas_ref(inst.image_index.get().floor().to_i32()) else { continue };
            items.push(Item {
                depth: inst.depth.get().into_inner(),
                atlas,
                image: Image::Sprite(inst.image_angle.get().into()),
                x: inst.x.get().into(),
                y: inst.y.get().into(),
                sx: inst.image_xscale.get().into(),
                sy: inst.image_yscale.get().into(),
                blend: inst.image_blend.get(),
                alpha: inst.image_alpha.get().into(),
            });
        }
        items.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        let (lo, hi) = view.clip_rect(
            origin,
            size[0] / game.unscaled_width.max(1) as f32,
            size[1] / game.unscaled_height.max(1) as f32,
        );
        let port = [
            lo[0].round() as i32,
            lo[1].round() as i32,
            (hi[0] - lo[0]).round() as i32,
            (hi[1] - lo[1]).round() as i32,
        ];
        let colour = if game.room.show_colour { game.room.colour } else { Colour::new(0.08, 0.09, 0.12) };
        Self { items, colour, view, port }
    }

    pub(super) fn draw(&self, r: &mut Renderer) {
        let v = self.view;
        let [x, y, w, h] = self.port;
        let (cw, ch) = (w + x.min(0), h + y.min(0));
        if cw <= 0 || ch <= 0 {
            return;
        }
        let sw = (v.src_w * f64::from(cw) / f64::from(w)).round().max(1.0);
        let sh = (v.src_h * f64::from(ch) / f64::from(h)).round().max(1.0);
        r.set_view(
            (v.src_x + v.src_w - sw) as i32,
            (v.src_y + v.src_h - sh) as i32,
            sw as i32,
            sh as i32,
            0.0,
            x.max(0),
            y.max(0),
            cw,
            ch,
        );
        r.clear_view(self.colour, 1.0);
        for i in &self.items {
            match i.image {
                Image::Sprite(a) => r.draw_sprite(i.atlas, i.x, i.y, i.sx, i.sy, a, i.blend, i.alpha),
                Image::Tile([l, t, w, h]) => {
                    r.draw_sprite_partial(i.atlas, l, t, w, h, i.x, i.y, i.sx, i.sy, 0.0, i.blend, i.alpha)
                },
                Image::Background(tx, ty) => r.draw_sprite_tiled(
                    i.atlas,
                    i.x,
                    i.y,
                    i.sx,
                    i.sy,
                    i.blend,
                    i.alpha,
                    tx.then_some(v.src_x + v.src_w),
                    ty.then_some(v.src_y + v.src_h),
                ),
            }
        }
    }
}
