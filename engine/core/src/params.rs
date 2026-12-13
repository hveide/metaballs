//! Every tunable value, and the presets that set groups of them.
//!
//! `Params` is a plain typed struct so the simulations and renderer read fields
//! directly. Presets are patches (a few keys and values) kept as JSON, applied
//! by round-tripping through `serde_json`; that only happens when the user
//! changes something, never per frame.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimKind {
    Lava,
    Drift,
    Flow,
    Cluster,
    Fluid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Raymarch,
    Slab,
    Splat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Heat,
    Height,
    Facing,
    Normal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PointerMode {
    None,
    Heat,
    Push,
    Pull,
    Stir,
    Swirl,
}

/// Field names match the lab's keys (camelCase in JSON). Lengths are in world
/// units, where 1.0 is half the short side of the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    // --- simulation
    pub sim: SimKind,
    pub seed: f32,
    pub depth: f32,
    pub buoyancy: f32,
    pub heat_rate: f32,
    pub cool_rate: f32,
    pub drag: f32,
    pub cohesion: f32,
    pub pool: f32,
    pub wander: f32,
    pub drift_range: f32,
    pub drift_rate: f32,
    pub flow_scale: f32,
    pub flow_speed: f32,
    pub cluster_radius: f32,
    pub cluster_spin: f32,
    pub cluster_core: f32,
    pub particles: f32,
    pub fluid_cohesion: f32,
    pub fluid_viscosity: f32,

    // --- scene: the far layer of massive out-of-focus blobs, and the camera
    pub back_count: f32,
    pub back_size: f32,
    pub back_blur: f32,
    pub back_fog: f32,
    pub back_speed: f32,
    pub back_depth: f32,
    pub parallax: f32,

    // --- tuning
    pub speed: f32,
    pub count: f32,
    pub size: f32,
    pub size_var: f32,
    pub blend: f32,

    // --- renderer
    pub engine: EngineKind,
    pub cam_dist: f32,
    pub field_scale: f32,

    // --- material
    pub diffuse: f32,
    pub wrap: f32,
    pub spec: f32,
    pub gloss: f32,
    pub rim: f32,
    pub rim_pow: f32,
    pub env: f32,
    pub metal: f32,
    pub emit: f32,
    pub ao: f32,
    pub sss: f32,
    pub glow_core: f32,
    pub irid: f32,

    // --- colors ("#rrggbb")
    pub col_a: String,
    pub col_b: String,
    pub bg_top: String,
    pub bg_bot: String,
    pub rim_col: String,
    pub light_col: String,
    pub halo_col: String,
    pub color_mode: ColorMode,
    pub halo: f32,
    pub lamp: f32,
    pub vignette: f32,

    // --- interaction
    pub pointer_mode: PointerMode,
    pub pointer_strength: f32,
    pub pointer_radius: f32,
    pub pointer_blob: f32,
    pub light_follow: f32,
    pub tilt: f32,
    pub tap_burst: f32,

    // --- power
    pub fps: f32,
    pub boost_fps: f32,
    pub res_scale: f32,
    pub max_dpr: f32,
    pub steps: f32,
    pub adaptive: bool,
    pub gpu_budget: f32,
    pub auto_saver: bool,

    // --- general: multipliers that stay put when a look or preset is picked
    pub size_mul: f32,
    pub count_mul: f32,
    pub speed_mul: f32,
    pub brightness: f32,

    // --- camera; angles in degrees
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub sway: f32,
    pub sway_speed: f32,
}

impl Params {
    /// Parallax belongs to the camera. It modifies enabled interactions but
    /// must never wake the pointer on its own. Some presets have no force.
    pub fn interaction_enabled(&self) -> bool {
        (self.pointer_mode != PointerMode::None && self.pointer_strength > 0.0)
            || self.pointer_blob > 0.0 || self.light_follow > 0.0 || self.tilt > 0.0 || self.tap_burst > 0.0
    }

    pub fn to_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    /// Apply a patch of lab keys. Unknown keys are ignored; a value of the
    /// wrong type leaves everything unchanged and returns false.
    pub fn patch(&mut self, patch: &Map<String, Value>) -> bool {
        let mut m = self.to_map();
        for (k, v) in patch {
            if m.contains_key(k) {
                m.insert(k.clone(), v.clone());
            }
        }
        match serde_json::from_value::<Params>(Value::Object(m)) {
            Ok(p) => {
                *self = p;
                true
            }
            Err(_) => false,
        }
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        self.to_map().remove(key)
    }

    pub fn set(&mut self, key: &str, value: Value) -> bool {
        let mut m = Map::new();
        m.insert(key.to_string(), value);
        self.patch(&m)
    }

    /// The particle fluid can only be drawn by the splat renderer.
    pub fn effective_engine(&self) -> EngineKind {
        if self.sim == SimKind::Fluid {
            EngineKind::Splat
        } else {
            self.engine
        }
    }

    /// The parameters with the General multipliers folded into the values
    /// they scale, which is the form the simulations read.
    pub fn resolved(&self) -> Params {
        let mut p = self.clone();
        p.size = (self.size * self.size_mul).clamp(0.04, 0.9);
        p.count = (self.count * self.count_mul).round().clamp(1.0, 23.0);
        p.particles = (self.particles * self.count_mul).round().clamp(40.0, 1024.0);
        p.speed = self.speed * self.speed_mul;
        p.size_mul = 1.0;
        p.count_mul = 1.0;
        p.speed_mul = 1.0;
        p
    }

    /// True when a change between the two needs the simulation rebuilt.
    pub fn needs_reset(&self, other: &Params) -> bool {
        self.sim != other.sim
            || self.seed != other.seed
            || self.count != other.count
            || self.size != other.size
            || self.size_var != other.size_var
            || self.particles != other.particles
            || self.pool != other.pool
            || self.cluster_core != other.cluster_core
    }
}

impl Default for Params {
    fn default() -> Self {
        presets().defaults.clone()
    }
}

// ------------------------------------------------------------------ presets

#[derive(Clone, Debug, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub note: String,
    pub p: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlKind {
    Range,
    Select,
    Toggle,
    Color,
}

/// Show a control only while `key` has one of `values`.
#[derive(Clone, Debug, Deserialize)]
pub struct When {
    pub key: String,
    #[serde(rename = "in")]
    pub values: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Control {
    #[serde(rename = "type")]
    pub kind: ControlKind,
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub min: f32,
    #[serde(default)]
    pub max: f32,
    #[serde(default)]
    pub step: f32,
    #[serde(default)]
    pub options: Vec<Value>,
    #[serde(default)]
    pub when: Option<When>,
}

impl Control {
    pub fn visible(&self, p: &Params) -> bool {
        match &self.when {
            None => true,
            Some(w) => match p.get(&w.key) {
                Some(Value::String(s)) => w.values.iter().any(|v| *v == s),
                _ => true,
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    pub label: String,
    /// Not part of the lab, and left alone by looks.
    #[serde(default)]
    pub app_only: bool,
    pub presets: Vec<Preset>,
    pub controls: Vec<Control>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Look {
    pub id: String,
    pub name: String,
    pub pick: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetFile {
    pub defaults: Params,
    pub reset_keys: Vec<String>,
    pub categories: Vec<Category>,
    pub looks: Vec<Look>,
}

impl PresetFile {
    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|c| c.id == id)
    }
    pub fn preset(&self, cat: &str, id: &str) -> Option<&Preset> {
        self.category(cat)?.presets.iter().find(|p| p.id == id)
    }
    pub fn look(&self, id: &str) -> Option<&Look> {
        self.looks.iter().find(|l| l.id == id)
    }
    /// Looks pick a preset in every category except these.
    pub fn outside_looks(&self, cat: &str) -> bool {
        cat == "power" || self.category(cat).is_some_and(|c| c.app_only)
    }
    /// Which category owns a parameter key.
    pub fn category_of(&self, key: &str) -> Option<&str> {
        self.categories
            .iter()
            .find(|c| c.controls.iter().any(|ctl| ctl.key == key))
            .map(|c| c.id.as_str())
    }
}

/// The presets exported from the lab, parsed once.
pub fn presets() -> &'static PresetFile {
    static P: OnceLock<PresetFile> = OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("../assets/presets.json")).expect("embedded presets.json is valid"))
}

// ------------------------------------------------------------------ state

/// Parameters plus which preset is selected in each category (absent once a
/// value in that category has been changed by hand). `sel["look"]` is the look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub params: Params,
    #[serde(default)]
    pub sel: BTreeMap<String, String>,
}

impl State {
    /// The lab's starting point: the Lava lamp look on the Balanced power preset.
    pub fn fresh() -> State {
        let mut s = State { params: presets().defaults.clone(), sel: BTreeMap::new() };
        s.apply_preset("power", "balanced");
        s.apply_look("lamp");
        s
    }

    pub fn apply_preset(&mut self, cat: &str, id: &str) -> bool {
        let Some(pr) = presets().preset(cat, id) else { return false };
        if !self.params.patch(&pr.p) {
            return false;
        }
        self.sel.insert(cat.to_string(), id.to_string());
        if !presets().outside_looks(cat) {
            self.sel.remove("look");
        }
        true
    }

    pub fn apply_look(&mut self, id: &str) -> bool {
        let Some(look) = presets().look(id) else { return false };
        for (cat, preset) in &look.pick {
            self.apply_preset(cat, preset);
        }
        self.sel.insert("look".to_string(), id.to_string());
        true
    }

    /// Change one value by hand. Its category stops showing a selected preset.
    pub fn set(&mut self, key: &str, value: Value) -> bool {
        if !self.params.set(key, value) {
            return false;
        }
        if let Some(cat) = presets().category_of(key) {
            self.sel.remove(cat);
            if !presets().outside_looks(cat) {
                self.sel.remove("look");
            }
        }
        true
    }

    /// Read a saved state, tolerating missing or unknown keys (older or newer
    /// versions of the app).
    pub fn from_json(v: &Value) -> State {
        let mut s = State::fresh();
        if let Some(Value::Object(saved)) = v.get("params") {
            // Key by key, so one bad value cannot discard the rest.
            for (k, val) in saved {
                s.params.set(k, val.clone());
            }
        }
        if let Some(Value::Object(sel)) = v.get("sel") {
            s.sel.clear();
            for (k, val) in sel {
                if let Value::String(id) = val {
                    s.sel.insert(k.clone(), id.clone());
                }
            }
        }
        s
    }
}

impl Default for State {
    fn default() -> Self {
        State::fresh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_presets_parse_and_apply() {
        let pf = presets();
        assert!(pf.categories.len() >= 8);
        // Every preset must be a valid patch, and every look must name real presets.
        for c in &pf.categories {
            for pr in &c.presets {
                let mut p = pf.defaults.clone();
                assert!(p.patch(&pr.p), "preset {}/{} does not apply", c.id, pr.id);
                for k in pr.p.keys() {
                    assert!(pf.defaults.get(k).is_some(), "preset {}/{} sets unknown key {k}", c.id, pr.id);
                }
            }
            for ctl in &c.controls {
                assert!(pf.defaults.get(&ctl.key).is_some(), "control for unknown key {}", ctl.key);
            }
        }
        for l in &pf.looks {
            for (cat, id) in &l.pick {
                assert!(pf.preset(cat, id).is_some(), "look {} picks missing {cat}/{id}", l.id);
            }
        }
    }

    #[test]
    fn reset_keys_match_the_lab() {
        let mut expected: Vec<&str> = presets().reset_keys.iter().map(|s| s.as_str()).collect();
        expected.sort();
        let mut ours = vec!["sim", "seed", "count", "size", "sizeVar", "particles", "pool", "clusterCore"];
        ours.sort();
        assert_eq!(expected, ours, "Params::needs_reset is out of date");
    }

    #[test]
    fn fresh_state_is_the_lava_lamp() {
        let s = State::fresh();
        assert_eq!(s.sel.get("look").map(String::as_str), Some("lamp"));
        assert_eq!(s.params.sim, SimKind::Lava);
        assert_eq!(s.params.back_count, 2.0);
        let mut t = s.clone();
        assert!(t.set("blend", serde_json::json!(0.9)));
        assert!(t.sel.get("tuning").is_none() && t.sel.get("look").is_none());
        assert!(!t.set("blend", serde_json::json!("nope")));
        let round = State::from_json(&serde_json::to_value(&t).unwrap());
        assert_eq!(round, t);
    }

    #[test]
    fn general_and_camera_survive_a_look_change() {
        let mut s = State::fresh();
        assert!(s.set("sizeMul", serde_json::json!(1.5)));
        assert!(s.apply_preset("camera", "orbit"));
        assert_eq!(s.sel.get("look").map(String::as_str), Some("lamp"), "app-only categories keep the look selected");
        assert!(s.apply_look("mercury"));
        assert_eq!(s.params.size_mul, 1.5);
        assert_eq!(s.params.sway, 10.0);
        let r = s.params.resolved();
        assert!((r.size - s.params.size * 1.5).abs() < 1e-6);
        assert_eq!(r.resolved(), r, "resolving twice changes nothing");
        // Defaults are neutral, so the app matches the lab until they are touched.
        let d = &presets().defaults;
        assert_eq!(d.resolved(), *d);
        assert_eq!((d.zoom, d.yaw, d.pitch, d.roll, d.sway, d.brightness), (1.0, 0.0, 0.0, 0.0, 0.0, 1.0));
    }
}
