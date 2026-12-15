use crate::{
    client_settings::{tr, Language},
    game::{
        recording::{
            overlay::{HitboxCategory, ObjectClassifier},
            record_settings::RecordSettings,
            window::{EmulatorContext, Openable, Window},
        },
        Game,
    },
    gml::Value,
    imgui_utils::TableColumnSetupCustomFunction,
    instance::{Field, Instance},
    math::Real,
};
use imgui::{TableColumnFlags, TableColumnSetup, TableFlags};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WatchTarget {
    Player,
    ObjectFirst(i32),
    InstanceId(i32),
    Global,
}

impl WatchTarget {
    fn encode(&self) -> String {
        match self {
            Self::Player => "player".to_owned(),
            Self::ObjectFirst(id) => format!("obj:{}", id),
            Self::InstanceId(id) => format!("inst:{}", id),
            Self::Global => "global".to_owned(),
        }
    }

    fn decode(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("player") {
            Some(Self::Player)
        } else if trimmed.eq_ignore_ascii_case("global") {
            Some(Self::Global)
        } else if let Some(rest) = trimmed.strip_prefix("obj:") {
            rest.parse::<i32>().ok().map(Self::ObjectFirst)
        } else if let Some(rest) = trimmed.strip_prefix("inst:") {
            rest.parse::<i32>().ok().map(Self::InstanceId)
        } else {
            None
        }
    }

    fn display_short(&self) -> String {
        match self {
            Self::Player => "Player".to_owned(),
            Self::ObjectFirst(id) => format!("obj#{}", id),
            Self::InstanceId(id) => format!("id#{}", id),
            Self::Global => "global".to_owned(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuiltinVar {
    X,
    Y,
    XPrev,
    YPrev,
    HSpeed,
    VSpeed,
    Speed,
    Direction,
    Gravity,
    Friction,
    ImageIndex,
    SpriteIndex,
    Alarm(usize),
    BBoxLeft,
    BBoxRight,
    BBoxTop,
    BBoxBottom,
}

impl BuiltinVar {
    const ALL_BASIC: &'static [(BuiltinVar, &'static str)] = &[
        (BuiltinVar::X, "x"),
        (BuiltinVar::Y, "y"),
        (BuiltinVar::XPrev, "xprevious"),
        (BuiltinVar::YPrev, "yprevious"),
        (BuiltinVar::HSpeed, "hspeed"),
        (BuiltinVar::VSpeed, "vspeed"),
        (BuiltinVar::Speed, "speed"),
        (BuiltinVar::Direction, "direction"),
        (BuiltinVar::Gravity, "gravity"),
        (BuiltinVar::Friction, "friction"),
        (BuiltinVar::ImageIndex, "image_index"),
        (BuiltinVar::SpriteIndex, "sprite_index"),
        (BuiltinVar::BBoxLeft, "bbox_left"),
        (BuiltinVar::BBoxRight, "bbox_right"),
        (BuiltinVar::BBoxTop, "bbox_top"),
        (BuiltinVar::BBoxBottom, "bbox_bottom"),
        (BuiltinVar::Alarm(0), "alarm[0]"),
        (BuiltinVar::Alarm(1), "alarm[1]"),
        (BuiltinVar::Alarm(2), "alarm[2]"),
    ];

    fn name(&self) -> String {
        match self {
            Self::X => "x".to_owned(),
            Self::Y => "y".to_owned(),
            Self::XPrev => "xprevious".to_owned(),
            Self::YPrev => "yprevious".to_owned(),
            Self::HSpeed => "hspeed".to_owned(),
            Self::VSpeed => "vspeed".to_owned(),
            Self::Speed => "speed".to_owned(),
            Self::Direction => "direction".to_owned(),
            Self::Gravity => "gravity".to_owned(),
            Self::Friction => "friction".to_owned(),
            Self::ImageIndex => "image_index".to_owned(),
            Self::SpriteIndex => "sprite_index".to_owned(),
            Self::Alarm(i) => format!("alarm[{}]", i),
            Self::BBoxLeft => "bbox_left".to_owned(),
            Self::BBoxRight => "bbox_right".to_owned(),
            Self::BBoxTop => "bbox_top".to_owned(),
            Self::BBoxBottom => "bbox_bottom".to_owned(),
        }
    }

    fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if let Some(inner) = t.strip_prefix("alarm[").and_then(|x| x.strip_suffix(']')) {
            return inner.parse::<usize>().ok().map(Self::Alarm);
        }
        Self::ALL_BASIC.iter().find(|(_, n)| *n == t).map(|(b, _)| *b)
    }

    fn read(&self, inst: &Instance) -> WatchValue {
        match *self {
            Self::X => WatchValue::Real(inst.x.get().into_inner()),
            Self::Y => WatchValue::Real(inst.y.get().into_inner()),
            Self::XPrev => WatchValue::Real(inst.xprevious.get().into_inner()),
            Self::YPrev => WatchValue::Real(inst.yprevious.get().into_inner()),
            Self::HSpeed => WatchValue::Real(inst.hspeed.get().into_inner()),
            Self::VSpeed => WatchValue::Real(inst.vspeed.get().into_inner()),
            Self::Speed => WatchValue::Real(inst.speed.get().into_inner()),
            Self::Direction => WatchValue::Real(inst.direction.get().into_inner()),
            Self::Gravity => WatchValue::Real(inst.gravity.get().into_inner()),
            Self::Friction => WatchValue::Real(inst.friction.get().into_inner()),
            Self::ImageIndex => WatchValue::Real(inst.image_index.get().into_inner()),
            Self::SpriteIndex => WatchValue::Real(f64::from(inst.sprite_index.get())),
            Self::Alarm(i) => inst
                .alarms
                .borrow()
                .get(&(i as u32))
                .copied()
                .map(|v| WatchValue::Real(f64::from(v)))
                .unwrap_or(WatchValue::Missing),
            Self::BBoxLeft => WatchValue::Real(f64::from(inst.bbox_left.get())),
            Self::BBoxRight => WatchValue::Real(f64::from(inst.bbox_right.get())),
            Self::BBoxTop => WatchValue::Real(f64::from(inst.bbox_top.get())),
            Self::BBoxBottom => WatchValue::Real(f64::from(inst.bbox_bottom.get())),
        }
    }

    fn write(&self, inst: &Instance, v: f64) {
        let r = Real::from(v);
        match *self {
            Self::X => {
                inst.x.set(r);
                inst.bbox_is_stale.set(true);
            },
            Self::Y => {
                inst.y.set(r);
                inst.bbox_is_stale.set(true);
            },
            Self::XPrev => inst.xprevious.set(r),
            Self::YPrev => inst.yprevious.set(r),
            Self::HSpeed => inst.hspeed.set(r),
            Self::VSpeed => inst.vspeed.set(r),
            Self::Speed => inst.speed.set(r),
            Self::Direction => inst.direction.set(r),
            Self::Gravity => inst.gravity.set(r),
            Self::Friction => inst.friction.set(r),
            Self::ImageIndex => inst.image_index.set(r),
            Self::SpriteIndex => inst.sprite_index.set(v.round() as i32),
            Self::Alarm(i) => {
                inst.alarms.borrow_mut().insert(i as u32, v.round() as i32);
            },
            Self::BBoxLeft => inst.bbox_left.set(v.round() as i32),
            Self::BBoxRight => inst.bbox_right.set(v.round() as i32),
            Self::BBoxTop => inst.bbox_top.set(v.round() as i32),
            Self::BBoxBottom => inst.bbox_bottom.set(v.round() as i32),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WatchVar {
    Builtin(BuiltinVar),
    CustomField(String),
    GlobalVar(String),
}

impl WatchVar {
    fn encode(&self) -> String {
        match self {
            Self::Builtin(b) => format!("builtin:{}", b.name()),
            Self::CustomField(n) => format!("field:{}", n),
            Self::GlobalVar(n) => format!("global:{}", n),
        }
    }

    fn decode(s: &str) -> Option<Self> {
        let t = s.trim();
        if let Some(rest) = t.strip_prefix("builtin:") {
            BuiltinVar::parse(rest).map(Self::Builtin)
        } else if let Some(rest) = t.strip_prefix("field:") {
            Some(Self::CustomField(rest.to_owned()))
        } else if let Some(rest) = t.strip_prefix("global:") {
            Some(Self::GlobalVar(rest.to_owned()))
        } else {
            None
        }
    }

    fn display_name(&self) -> String {
        match self {
            Self::Builtin(b) => b.name(),
            Self::CustomField(n) | Self::GlobalVar(n) => n.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum WatchValue {
    Real(f64),
    Str(String),
    Missing,
}

impl WatchValue {
    fn from_gml(v: &Value) -> Self {
        match v {
            Value::Real(r) => Self::Real(r.into_inner()),
            Value::Str(s) => Self::Str(s.to_string()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct WatchEntry {
    pub id: u64,
    pub label: String,
    pub target: WatchTarget,
    pub var: WatchVar,
    pub show_on_hud: bool,
    pub show_delta: bool,
    pub precision: u8,
    pub freeze_value: Option<f64>,
    pub last_value: WatchValue,
    pub prev_value: Option<WatchValue>,
    pub last_eval_frame: Option<usize>,
}

impl WatchEntry {
    pub fn format_value(&self) -> String {
        format_watch_value(&self.last_value, self.precision)
    }

    pub fn format_delta(&self) -> String {
        format_watch_delta(self.prev_value.as_ref(), &self.last_value, self.precision)
    }
}

pub fn format_watch_value(val: &WatchValue, precision: u8) -> String {
    match val {
        WatchValue::Real(v) => {
            let p = (precision as usize).min(8);
            format!("{:.*}", p, v)
        },
        WatchValue::Str(s) => format!("\"{}\"", s),
        WatchValue::Missing => "—".to_owned(),
    }
}

pub fn format_watch_delta(prev: Option<&WatchValue>, cur: &WatchValue, precision: u8) -> String {
    match (prev, cur) {
        (Some(WatchValue::Real(p)), WatchValue::Real(c)) => {
            let diff = *c - *p;
            let p_dec = (precision as usize).min(8);
            if diff.abs() < 1e-12 {
                format!("{:+.*}", p_dec, 0.0)
            } else {
                format!("{:+.*}", p_dec, diff)
            }
        },
        _ => "—".to_owned(),
    }
}

pub struct WatchStore {
    pub entries: Vec<WatchEntry>,
    pub next_id: u64,
    pub hud_enabled: bool,
    pub hud_pos: [f32; 2],
    pub path: PathBuf,
    pub persist: bool,
}

impl WatchStore {
    pub fn load_or_default(project_path: &Path, persist: bool) -> Self {
        let path = project_path.join("watch_list.ini");
        let mut store = Self {
            entries: Vec::new(),
            next_id: 1,
            hud_enabled: true,
            hud_pos: [12.0, 28.0],
            path: path.clone(),
            persist,
        };
        if !persist {
            return store;
        }
        if let Ok(ini) = ini::Ini::load_from_file(&path) {
            let parse_bool = |v: &str| v == "1" || v.eq_ignore_ascii_case("true");
            if let Some(sec) = ini.section(Some("hud")) {
                if let Some(v) = sec.get("enabled") {
                    store.hud_enabled = parse_bool(v);
                }
                if let Some(v) = sec.get("x").and_then(|s| s.parse::<f32>().ok()) {
                    store.hud_pos[0] = v;
                }
                if let Some(v) = sec.get("y").and_then(|s| s.parse::<f32>().ok()) {
                    store.hud_pos[1] = v;
                }
            }
            let count = ini
                .section(Some("meta"))
                .and_then(|sec| sec.get("count"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            for i in 0..count {
                let sec_name = format!("watch_{}", i);
                if let Some(sec) = ini.section(Some(sec_name.as_str())) {
                    let Some(target) = sec.get("target").and_then(WatchTarget::decode) else {
                        continue;
                    };
                    let Some(var) = sec.get("var").and_then(WatchVar::decode) else {
                        continue;
                    };
                    let label = sec
                        .get("label")
                        .map(|s| s.to_owned())
                        .unwrap_or_else(|| var.display_name());
                    let show_on_hud = sec.get("hud").map(parse_bool).unwrap_or(true);
                    let show_delta = sec.get("delta").map(parse_bool).unwrap_or(true);
                    let precision = sec
                        .get("precision")
                        .and_then(|s| s.parse::<u8>().ok())
                        .unwrap_or(4)
                        .min(8);
                    let freeze_value = sec.get("freeze").and_then(|s| s.parse::<f64>().ok());
                    let id = store.next_id;
                    store.next_id += 1;
                    store.entries.push(WatchEntry {
                        id,
                        label,
                        target,
                        var,
                        show_on_hud,
                        show_delta,
                        precision,
                        freeze_value,
                        last_value: WatchValue::Missing,
                        prev_value: None,
                        last_eval_frame: None,
                    });
                }
            }
        }
        store
    }

    pub fn save(&self) {
        if !self.persist {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut ini = ini::Ini::new();
        let b = |v: bool| if v { "1" } else { "0" };
        ini.with_section(Some("hud"))
            .set("enabled", b(self.hud_enabled))
            .set("x", format!("{:.1}", self.hud_pos[0]))
            .set("y", format!("{:.1}", self.hud_pos[1]));
        ini.with_section(Some("meta")).set("count", self.entries.len().to_string());
        for (i, entry) in self.entries.iter().enumerate() {
            let sec_name = format!("watch_{}", i);
            let mut sec = ini.with_section(Some(sec_name));
            sec.set("label", entry.label.as_str())
                .set("target", entry.target.encode())
                .set("var", entry.var.encode())
                .set("hud", b(entry.show_on_hud))
                .set("delta", b(entry.show_delta))
                .set("precision", entry.precision.to_string());
            if let Some(fv) = entry.freeze_value {
                sec.set("freeze", format!("{:.6}", fv));
            }
        }
        let _ = ini.write_to_file(&self.path);
    }

    pub fn add_entry(
        &mut self,
        label: String,
        target: WatchTarget,
        var: WatchVar,
        precision: u8,
        show_on_hud: bool,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(WatchEntry {
            id,
            label,
            target,
            var,
            show_on_hud,
            show_delta: true,
            precision: precision.min(8),
            freeze_value: None,
            last_value: WatchValue::Missing,
            prev_value: None,
            last_eval_frame: None,
        });
        self.save();
    }

    pub fn evaluate_all(
        &mut self,
        game: &Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        current_frame: usize,
    ) {
        if self.entries.is_empty() {
            return;
        }
        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            0,
        );
        let player_handle = resolve_player_handle(game, classifier);

        for entry in &mut self.entries {
            let val = read_watch_value(game, player_handle, &entry.target, &entry.var);
            if entry.last_eval_frame != Some(current_frame) {
                entry.prev_value = Some(entry.last_value.clone());
                entry.last_eval_frame = Some(current_frame);
            }
            entry.last_value = val;
        }
    }

    pub fn apply_freezes(
        &self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
    ) {
        if !self.entries.iter().any(|e| e.freeze_value.is_some()) {
            return;
        }
        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            0,
        );
        let player_handle = resolve_player_handle(game, classifier);

        for entry in &self.entries {
            let Some(fv) = entry.freeze_value else {
                continue;
            };
            match (&entry.target, &entry.var) {
                (WatchTarget::Global, WatchVar::GlobalVar(name)) | (_, WatchVar::GlobalVar(name)) => {
                    for (&fid, field) in game.globals.fields.iter_mut() {
                        if game.compiler.get_field_name(fid).as_deref() == Some(name.as_str()) {
                            if let Field::Single(v) = field {
                                *v = Value::Real(Real::from(fv));
                            }
                            break;
                        }
                    }
                },
                (target, WatchVar::Builtin(b)) => {
                    if let Some(handle) = resolve_target_handle(game, player_handle, *target) {
                        let inst = game.room.instance_list.get(handle);
                        b.write(inst, fv);
                    }
                },
                (target, WatchVar::CustomField(name)) => {
                    if let Some(handle) = resolve_target_handle(game, player_handle, *target) {
                        let inst = game.room.instance_list.get(handle);
                        let mut fields = inst.fields.borrow_mut();
                        for (&fid, field) in fields.iter_mut() {
                            if game.compiler.get_field_name(fid).as_deref() == Some(name.as_str()) {
                                if let Field::Single(v) = field {
                                    *v = Value::Real(Real::from(fv));
                                }
                                break;
                            }
                        }
                    }
                },
            }
        }
    }
}

fn resolve_player_handle(game: &Game, classifier: &ObjectClassifier) -> Option<usize> {
    if let Some(pid) = classifier.primary_player_id() {
        let mut iter_id = game.room.instance_list.iter_by_identity(pid);
        if let Some(handle) = iter_id.next(&game.room.instance_list) {
            return Some(handle);
        }
    }
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        if classifier.category_of(inst.object_index.get()) == HitboxCategory::Player {
            return Some(handle);
        }
    }
    None
}

fn resolve_target_handle(game: &Game, player_handle: Option<usize>, target: WatchTarget) -> Option<usize> {
    match target {
        WatchTarget::Player => player_handle,
        WatchTarget::ObjectFirst(obj_id) => {
            let mut iter = game.room.instance_list.iter_by_identity(obj_id);
            iter.next(&game.room.instance_list)
        },
        WatchTarget::InstanceId(inst_id) => game.room.instance_list.get_by_instid(inst_id),
        WatchTarget::Global => None,
    }
}

fn read_watch_value(game: &Game, player_handle: Option<usize>, target: &WatchTarget, var: &WatchVar) -> WatchValue {
    match (target, var) {
        (WatchTarget::Global, WatchVar::GlobalVar(name)) | (_, WatchVar::GlobalVar(name)) => {
            for (&fid, field) in game.globals.fields.iter() {
                if game.compiler.get_field_name(fid).as_deref() == Some(name.as_str()) {
                    return match field {
                        Field::Single(v) => WatchValue::from_gml(v),
                        Field::Array(_) => WatchValue::Str("[array]".to_owned()),
                    };
                }
            }
            WatchValue::Missing
        },
        (WatchTarget::Global, _) => WatchValue::Missing,
        (t, WatchVar::Builtin(b)) => {
            let Some(handle) = resolve_target_handle(game, player_handle, *t) else {
                return WatchValue::Missing;
            };
            b.read(game.room.instance_list.get(handle))
        },
        (t, WatchVar::CustomField(name)) => {
            let Some(handle) = resolve_target_handle(game, player_handle, *t) else {
                return WatchValue::Missing;
            };
            let inst = game.room.instance_list.get(handle);
            let fields = inst.fields.borrow();
            for (&fid, field) in fields.iter() {
                if game.compiler.get_field_name(fid).as_deref() == Some(name.as_str()) {
                    return match field {
                        Field::Single(v) => WatchValue::from_gml(v),
                        Field::Array(_) => WatchValue::Str("[array]".to_owned()),
                    };
                }
            }
            WatchValue::Missing
        },
    }
}

pub fn draw_hud_overlay(
    ui: &imgui::Ui,
    game: &Game,
    viewport_pos: [f32; 2],
    viewport_size: [f32; 2],
    store: &mut WatchStore,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    current_frame: usize,
) {
    if !store.hud_enabled || !store.entries.iter().any(|e| e.show_on_hud) {
        return;
    }
    store.evaluate_all(game, classifier, record_settings, current_frame);
    let hud_lines: Vec<String> = store
        .entries
        .iter()
        .filter(|e| e.show_on_hud)
        .map(|e| {
            if e.show_delta {
                format!("{}: {} ({})", e.label, e.format_value(), e.format_delta())
            } else {
                format!("{}: {}", e.label, e.format_value())
            }
        })
        .collect();
    if hud_lines.is_empty() {
        return;
    }

    let line_h = ui.text_line_height_with_spacing().max(15.0);
    let max_chars = hud_lines.iter().map(|s| s.chars().count()).max().unwrap_or(10);
    let box_w = ((max_chars as f32) * 7.2 + 16.0).clamp(130.0, (viewport_size[0] - 16.0).max(130.0));
    let box_h = (hud_lines.len() as f32) * line_h + 10.0;
    let x0 = viewport_pos[0] + store.hud_pos[0].clamp(4.0, (viewport_size[0] - box_w - 4.0).max(4.0));
    let y0 = viewport_pos[1] + store.hud_pos[1].clamp(4.0, (viewport_size[1] - box_h - 4.0).max(4.0));

    let draw_list = ui.get_window_draw_list();
    draw_list
        .add_rect([x0, y0], [x0 + box_w, y0 + box_h], [0.05, 0.06, 0.09, 0.78])
        .filled(true)
        .rounding(4.0)
        .build();
    draw_list
        .add_rect([x0, y0], [x0 + box_w, y0 + box_h], [0.35, 0.75, 0.95, 0.65])
        .rounding(4.0)
        .thickness(1.0)
        .build();

    let mut y = y0 + 5.0;
    for line in &hud_lines {
        draw_list.add_text([x0 + 8.0, y], [0.92, 0.96, 1.0, 1.0], line);
        y += line_h;
    }
}

pub struct WatchWindow {
    is_open: bool,
    target_kind: usize,
    target_id_buf: i32,
    var_kind: usize,
    builtin_idx: usize,
    name_buf: String,
    label_buf: String,
    precision_buf: i32,
    new_hud: bool,
}

impl WatchWindow {
    pub fn new() -> Self {
        Self {
            is_open: true,
            target_kind: 0,
            target_id_buf: 0,
            var_kind: 0,
            builtin_idx: 0,
            name_buf: String::new(),
            label_buf: String::new(),
            precision_buf: 4,
            new_hud: true,
        }
    }

    fn window_title(lang: Language) -> &'static str {
        tr(lang, "RAM / Instance Watch", "Наблюдение за ОЗУ / инстансами")
    }
}

impl Window for WatchWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        None
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        info.watch_store.evaluate_all(
            info.game,
            info.object_classifier,
            info.record_settings,
            info.config.current_frame,
        );

        let mut is_open = self.is_open;
        let title = format!("{}###RAMWatchWindow", Self::window_title(lang));
        info.frame
            .window(&title)
            .opened(&mut is_open)
            .size([540.0, 380.0], imgui::Condition::FirstUseEver)
            .build(|| {
                if info.frame.checkbox(
                    tr(lang, "Show HUD Overlay##rw_hud", "Показывать HUD поверх игры##rw_hud"),
                    &mut info.watch_store.hud_enabled,
                ) {
                    info.watch_store.save();
                }
                info.frame.same_line();
                if info.frame.button(tr(lang, "+ Player X/Y", "+ Игрок X/Y")) {
                    info.watch_store
                        .add_entry("x".into(), WatchTarget::Player, WatchVar::Builtin(BuiltinVar::X), 4, true);
                    info.watch_store
                        .add_entry("y".into(), WatchTarget::Player, WatchVar::Builtin(BuiltinVar::Y), 4, true);
                }
                info.frame.same_line();
                if info.frame.button(tr(lang, "+ H/VSpeed", "+ Скорость H/V")) {
                    info.watch_store.add_entry(
                        "hspeed".into(),
                        WatchTarget::Player,
                        WatchVar::Builtin(BuiltinVar::HSpeed),
                        4,
                        true,
                    );
                    info.watch_store.add_entry(
                        "vspeed".into(),
                        WatchTarget::Player,
                        WatchVar::Builtin(BuiltinVar::VSpeed),
                        4,
                        true,
                    );
                }
                info.frame.same_line();
                if info.frame.button(tr(lang, "+ BBox", "+ Хитбокс BBox")) {
                    for (lbl, b) in [
                        ("bbox_l", BuiltinVar::BBoxLeft),
                        ("bbox_r", BuiltinVar::BBoxRight),
                        ("bbox_t", BuiltinVar::BBoxTop),
                        ("bbox_b", BuiltinVar::BBoxBottom),
                    ] {
                        info.watch_store
                            .add_entry(lbl.into(), WatchTarget::Player, WatchVar::Builtin(b), 0, true);
                    }
                }

                info.frame.separator();

                // Add custom watch row
                let targets = [
                    tr(lang, "Player", "Игрок"),
                    tr(lang, "Object ID", "Объект ID"),
                    tr(lang, "Instance ID", "Инстанс ID"),
                    tr(lang, "Global", "Глобальная"),
                ];
                info.frame.set_next_item_width(110.0);
                info.frame.combo_simple_string("##rw_tgt", &mut self.target_kind, &targets);
                if self.target_kind == 1 || self.target_kind == 2 {
                    info.frame.same_line();
                    info.frame.set_next_item_width(80.0);
                    info.frame.input_int("ID##rw_tid", &mut self.target_id_buf).build();
                }

                if self.target_kind == 3 {
                    self.var_kind = 2;
                } else {
                    info.frame.same_line();
                    let vkinds = [
                        tr(lang, "Builtin", "Встроенная"),
                        tr(lang, "Field", "Поле"),
                        tr(lang, "Global", "Глобал"),
                    ];
                    info.frame.set_next_item_width(95.0);
                    info.frame.combo_simple_string("##rw_vk", &mut self.var_kind, &vkinds);
                }

                info.frame.same_line();
                if self.var_kind == 0 {
                    let bnames: Vec<&'static str> = BuiltinVar::ALL_BASIC.iter().map(|(_, n)| *n).collect();
                    info.frame.set_next_item_width(115.0);
                    info.frame.combo_simple_string("##rw_bi", &mut self.builtin_idx, &bnames);
                } else {
                    info.frame.set_next_item_width(120.0);
                    info.frame
                        .input_text("##rw_vname", &mut self.name_buf)
                        .hint(tr(lang, "var name", "имя перем."))
                        .build();
                }

                info.frame.set_next_item_width(115.0);
                info.frame
                    .input_text("##rw_lbl", &mut self.label_buf)
                    .hint(tr(lang, "label (opt)", "метка (опц)"))
                    .build();
                info.frame.same_line();
                info.frame.set_next_item_width(60.0);
                info.frame.input_int("Prec##rw_pr", &mut self.precision_buf).build();
                self.precision_buf = self.precision_buf.clamp(0, 8);
                info.frame.same_line();
                info.frame.checkbox("HUD##rw_nhud", &mut self.new_hud);
                info.frame.same_line();
                if info.frame.button(tr(lang, "Add Watch##rw_add", "Добавить##rw_add")) {
                    let target = match self.target_kind {
                        0 => WatchTarget::Player,
                        1 => WatchTarget::ObjectFirst(self.target_id_buf),
                        2 => WatchTarget::InstanceId(self.target_id_buf),
                        _ => WatchTarget::Global,
                    };
                    let var = match self.var_kind {
                        0 => WatchVar::Builtin(
                            BuiltinVar::ALL_BASIC
                                .get(self.builtin_idx)
                                .map(|(b, _)| *b)
                                .unwrap_or(BuiltinVar::X),
                        ),
                        1 => WatchVar::CustomField(self.name_buf.trim().to_owned()),
                        _ => WatchVar::GlobalVar(self.name_buf.trim().to_owned()),
                    };
                    let valid_name = match &var {
                        WatchVar::Builtin(_) => true,
                        WatchVar::CustomField(s) | WatchVar::GlobalVar(s) => !s.is_empty(),
                    };
                    if valid_name {
                        let lbl = if self.label_buf.trim().is_empty() {
                            var.display_name()
                        } else {
                            self.label_buf.trim().to_owned()
                        };
                        info.watch_store
                            .add_entry(lbl, target, var, self.precision_buf as u8, self.new_hud);
                        self.label_buf.clear();
                    }
                }

                info.frame.separator();

                let mut delete_idx: Option<usize> = None;
                let mut move_swap: Option<(usize, usize)> = None;
                let mut changed = false;

                if let Some(_t) = info.frame.begin_table_with_sizing(
                    "##rw_table",
                    6,
                    TableFlags::BORDERS | TableFlags::ROW_BG | TableFlags::SCROLL_Y | TableFlags::RESIZABLE,
                    info.frame.content_region_avail(),
                    0.0,
                ) {
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        tr(lang, "Label", "Метка"),
                        TableColumnFlags::WIDTH_FIXED,
                        95.0,
                    ));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        tr(lang, "Target/Var", "Объект/Поле"),
                        TableColumnFlags::WIDTH_FIXED,
                        120.0,
                    ));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        tr(lang, "Value", "Значение"),
                        TableColumnFlags::WIDTH_FIXED,
                        95.0,
                    ));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        "Delta",
                        TableColumnFlags::WIDTH_FIXED,
                        75.0,
                    ));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        tr(lang, "Freeze", "Замор."),
                        TableColumnFlags::WIDTH_FIXED,
                        95.0,
                    ));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        "Ops",
                        TableColumnFlags::WIDTH_FIXED,
                        90.0,
                    ));
                    info.frame.table_headers_row();

                    let n = info.watch_store.entries.len();
                    for idx in 0..n {
                        info.frame.table_next_row();
                        let entry = &mut info.watch_store.entries[idx];
                        let eid = entry.id;

                        info.frame.table_set_column_index(0);
                        info.frame.text(&entry.label);

                        info.frame.table_set_column_index(1);
                        info.frame.text_disabled(format!("{}:{}", entry.target.display_short(), entry.var.display_name()));

                        info.frame.table_set_column_index(2);
                        info.frame.text(entry.format_value());

                        info.frame.table_set_column_index(3);
                        info.frame.text_disabled(entry.format_delta());

                        info.frame.table_set_column_index(4);
                        let mut frozen = entry.freeze_value.is_some();
                        if info.frame.checkbox(&format!("##rw_fr_{}", eid), &mut frozen) {
                            if frozen {
                                let seed = match entry.last_value {
                                    WatchValue::Real(r) => r,
                                    _ => 0.0,
                                };
                                entry.freeze_value = Some(seed);
                            } else {
                                entry.freeze_value = None;
                            }
                            changed = true;
                        }
                        if let Some(ref mut fv) = entry.freeze_value {
                            info.frame.same_line();
                            info.frame.set_next_item_width(60.0);
                            let mut fv32 = *fv as f32;
                            if info.frame.input_float(&format!("##rw_fv_{}", eid), &mut fv32).build() {
                                *fv = fv32 as f64;
                                changed = true;
                            }
                        }

                        info.frame.table_set_column_index(5);
                        if info.frame.checkbox(&format!("H##rw_h_{}", eid), &mut entry.show_on_hud) {
                            changed = true;
                        }
                        if idx > 0 {
                            info.frame.same_line();
                            if info.frame.small_button(&format!("^##rw_up_{}", eid)) {
                                move_swap = Some((idx, idx - 1));
                            }
                        }
                        info.frame.same_line();
                        if info.frame.small_button(&format!("X##rw_del_{}", eid)) {
                            delete_idx = Some(idx);
                        }
                    }
                }

                if let Some((a, b)) = move_swap {
                    info.watch_store.entries.swap(a, b);
                    changed = true;
                }
                if let Some(d) = delete_idx {
                    info.watch_store.entries.remove(d);
                    changed = true;
                }
                if changed {
                    info.watch_store
                        .apply_freezes(info.game, info.object_classifier, info.record_settings);
                    info.watch_store.save();
                }
            });
        self.is_open = is_open;
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn name(&self) -> String {
        "RAM / Instance Watch".to_owned()
    }
}

impl Openable<Self> for WatchWindow {
    fn window_name() -> &'static str {
        "RAM / Instance Watch"
    }

    fn open(_id: usize) -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn watch_store_ini_roundtrip_and_delta_formatting() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_watch_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut store = WatchStore::load_or_default(&dir, true);
        store.hud_enabled = false;
        store.hud_pos = [24.5, 40.0];
        store.add_entry("px".into(), WatchTarget::Player, WatchVar::Builtin(BuiltinVar::X), 4, true);
        store.add_entry(
            "spd".into(),
            WatchTarget::ObjectFirst(12),
            WatchVar::Builtin(BuiltinVar::VSpeed),
            3,
            false,
        );
        store.add_entry(
            "grav_dir".into(),
            WatchTarget::InstanceId(100042),
            WatchVar::CustomField("gravDir".into()),
            2,
            true,
        );
        store.add_entry(
            "deaths".into(),
            WatchTarget::Global,
            WatchVar::GlobalVar("death".into()),
            0,
            true,
        );
        store.entries[0].freeze_value = Some(128.5);
        store.save();

        let loaded = WatchStore::load_or_default(&dir, true);
        assert!(!loaded.hud_enabled);
        assert!((loaded.hud_pos[0] - 24.5).abs() < 0.2);
        assert!((loaded.hud_pos[1] - 40.0).abs() < 0.2);
        assert_eq!(loaded.entries.len(), 4);
        assert_eq!(loaded.entries[0].target, WatchTarget::Player);
        assert_eq!(loaded.entries[0].var, WatchVar::Builtin(BuiltinVar::X));
        assert_eq!(loaded.entries[0].freeze_value, Some(128.5));
        assert_eq!(loaded.entries[1].target, WatchTarget::ObjectFirst(12));
        assert_eq!(loaded.entries[2].target, WatchTarget::InstanceId(100042));
        assert_eq!(loaded.entries[2].var, WatchVar::CustomField("gravDir".into()));
        assert_eq!(loaded.entries[3].target, WatchTarget::Global);
        assert_eq!(loaded.entries[3].var, WatchVar::GlobalVar("death".into()));

        assert_eq!(format_watch_value(&WatchValue::Real(12.34567), 3), "12.346");
        assert_eq!(
            format_watch_delta(Some(&WatchValue::Real(10.0)), &WatchValue::Real(12.5), 2),
            "+2.50"
        );
        assert_eq!(format_watch_delta(None, &WatchValue::Real(12.5), 2), "—");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
