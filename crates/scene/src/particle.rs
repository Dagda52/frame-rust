//! Clean-room `serde` data model for Wallpaper Engine `particles/*.json` presets
//! and `scene.json` particle `instanceoverride` parameters (`docs/formats/particles.md`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scene::parse_vec3_str;

/// Root `particles/*.json` particle system preset.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ParticleDefinition {
    /// Material JSON path (e.g. `"materials/presets/rainperspective.json"`).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub material: Option<String>,
    /// Maximum live particle count.
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub maxcount: Option<u32>,
    /// Pre-warm time in seconds simulated at startup.
    #[serde(default, deserialize_with = "crate::flex::opt_f32")]
    pub starttime: Option<f32>,
    /// Spritesheet animation speed multiplier.
    #[serde(default, deserialize_with = "crate::flex::opt_f32")]
    pub sequencemultiplier: Option<f32>,
    /// Spritesheet playback mode (`"sequence"`, `"randomframe"`, etc.).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub animationmode: Option<String>,
    /// Bitflags (e.g. `4` = world/perspective hints).
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub flags: Option<u32>,
    /// Particle spawn emitters.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub emitter: Vec<ParticleEntry>,
    /// Per-particle initializers executed on spawn.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub initializer: Vec<ParticleEntry>,
    /// Per-frame simulation operators.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub operator: Vec<ParticleEntry>,
    /// Visual renderers (`sprite`, `spritetrail`, `rope`).
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub renderer: Vec<ParticleEntry>,
    /// Optional control points (`id` 0..7).
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub controlpoint: Vec<ParticleControlPoint>,
    /// Optional child sub-emitters.
    #[serde(default, deserialize_with = "crate::flex::opt_vec_lenient")]
    pub children: Option<Vec<ParticleChild>>,
    /// Any unmodeled top-level particle fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

impl ParticleDefinition {
    /// Parses a `particles/*.json` preset string (with JSONC tolerance).
    pub fn parse_str(json: &str) -> std::result::Result<Self, serde_json::Error> {
        let clean = crate::jsonc::sanitize_jsonc(json);
        serde_json::from_str(&clean)
    }
}

/// Generic emitter / initializer / operator / renderer entry inside `particles/*.json`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ParticleEntry {
    /// Optional numeric ID.
    #[serde(default, deserialize_with = "crate::flex::opt_u64")]
    pub id: Option<u64>,
    /// Entry kind name (e.g. `"sphererandom"`, `"lifetimerandom"`, `"movement"`, `"spritetrail"`).
    #[serde(default, deserialize_with = "crate::flex::string_or_default")]
    pub name: String,
    /// Remaining key-value parameters specific to this entry kind.
    #[serde(flatten)]
    pub params: BTreeMap<String, Value>,
}

impl ParticleEntry {
    /// Reads a float parameter by key, accepting numbers or numeric strings.
    #[must_use]
    pub fn get_f32(&self, key: &str) -> Option<f32> {
        value_to_f32(self.params.get(key)?)
    }

    /// Reads a 3D vector parameter (`"x y z"` or scalar broadcast `[s, s, s]`).
    #[must_use]
    pub fn get_vec3(&self, key: &str) -> Option<[f32; 3]> {
        value_to_vec3(self.params.get(key)?)
    }

    /// Reads a text parameter.
    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.params.get(key)?.as_str()
    }

    /// Reads a pair of numbers (`"min max"`).
    #[must_use]
    pub fn get_pair(&self, key: &str) -> Option<[f32; 2]> {
        let mut numbers = self.get_str(key)?.split_whitespace().map(str::parse);
        Some([numbers.next()?.ok()?, numbers.next()?.ok()?])
    }

    /// Reads a color parameter (`"r g b"`), normalizing `0..255` WE particle colors to `0.0..1.0`.
    #[must_use]
    pub fn get_color_rgb(&self, key: &str) -> Option<[f32; 3]> {
        let mut v = self.get_vec3(key)?;
        if v[0] > 1.0 || v[1] > 1.0 || v[2] > 1.0 {
            v[0] /= 255.0;
            v[1] /= 255.0;
            v[2] /= 255.0;
        }
        Some([
            v[0].clamp(0.0, 2.0),
            v[1].clamp(0.0, 2.0),
            v[2].clamp(0.0, 2.0),
        ])
    }
}

/// Control point anchor inside `particles/*.json`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ParticleControlPoint {
    /// Control point slot ID.
    #[serde(default, deserialize_with = "crate::flex::u32_or_default")]
    pub id: u32,
    /// Bitflags.
    #[serde(default, deserialize_with = "crate::flex::u32_or_default")]
    pub flags: u32,
    /// Local offset `"x y z"`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub offset: Option<String>,
}

/// Child particle sub-emitter reference.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ParticleChild {
    /// Optional ID.
    #[serde(default, deserialize_with = "crate::flex::opt_u64")]
    pub id: Option<u64>,
    /// Path to child `particles/*.json`.
    #[serde(default, deserialize_with = "crate::flex::string_or_default")]
    pub name: String,
    /// Attachment type (`"eventfollow"`, `"static"`, ...).
    #[serde(rename = "type", default, deserialize_with = "crate::flex::opt_string")]
    pub child_type: Option<String>,
    /// Local child origin offset `"x y z"`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub origin: Option<String>,
    /// Local child scale `"x y z"`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub scale: Option<String>,
    /// Local child Euler angles `"x y z"`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub angles: Option<String>,
    /// Maximum child particle count.
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub maxcount: Option<u32>,
}

/// Parsed per-instance multiplier overrides from `scene.json` `objects[i].instanceoverride`.
#[derive(Debug, Clone)]
pub struct ParticleInstanceOverride {
    /// Opacity multiplier (default `1.0`).
    pub alpha: f32,
    /// Multiplies how many particles come out (default `1.0`). How many fit does not change.
    pub count: f32,
    /// Lifetime multiplier (default `1.0`).
    pub lifetime: f32,
    /// How fast the time of the whole system runs (default `1.0`).
    pub rate: f32,
    /// Particle size multiplier (default `1.0`).
    pub size: f32,
    /// Motion speed multiplier (default `1.0`).
    pub speed: f32,
    /// Optional normalized RGB color override (`colorn` or `color`).
    pub color_override: Option<[f32; 3]>,
}

impl Default for ParticleInstanceOverride {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            count: 1.0,
            lifetime: 1.0,
            rate: 1.0,
            size: 1.0,
            speed: 1.0,
            color_override: None,
        }
    }
}

impl ParticleInstanceOverride {
    /// Extracts instance override multipliers from a `scene.json` `instanceoverride` JSON object.
    #[must_use]
    pub fn from_json(val: Option<&Value>, user_props: &BTreeMap<String, Value>) -> Self {
        let mut out = Self::default();
        let Some(obj) = val.and_then(Value::as_object) else {
            return out;
        };
        if let Some(v) = obj.get("alpha").and_then(|v| resolve_f32(v, user_props)) {
            out.alpha = v.max(0.0);
        }
        if let Some(v) = obj.get("count").and_then(|v| resolve_f32(v, user_props)) {
            out.count = v.max(0.0);
        }
        if let Some(v) = obj.get("lifetime").and_then(|v| resolve_f32(v, user_props)) {
            out.lifetime = v.max(0.01);
        }
        if let Some(v) = obj.get("rate").and_then(|v| resolve_f32(v, user_props)) {
            out.rate = v.max(0.0);
        }
        if let Some(v) = obj.get("size").and_then(|v| resolve_f32(v, user_props)) {
            out.size = v.max(0.01);
        }
        if let Some(v) = obj.get("speed").and_then(|v| resolve_f32(v, user_props)) {
            out.speed = v.max(0.0);
        }
        if let Some(c) = obj
            .get("colorn")
            .or_else(|| obj.get("color"))
            .and_then(|v| resolve_vec3(v, user_props))
        {
            let mut rgb = c;
            if rgb[0] > 1.0 || rgb[1] > 1.0 || rgb[2] > 1.0 {
                rgb[0] /= 255.0;
                rgb[1] /= 255.0;
                rgb[2] /= 255.0;
            }
            out.color_override = Some(rgb);
        }
        out
    }
}

fn unwrap_dynamic<'a>(val: &'a Value, user_props: &'a BTreeMap<String, Value>) -> &'a Value {
    if let Some(obj) = val.as_object() {
        if let Some(user_key) = obj.get("user").and_then(Value::as_str)
            && let Some(prop_val) = user_props.get(user_key)
        {
            return prop_val;
        }
        if let Some(base) = obj.get("value") {
            return base;
        }
    }
    val
}

fn resolve_f32(val: &Value, user_props: &BTreeMap<String, Value>) -> Option<f32> {
    value_to_f32(unwrap_dynamic(val, user_props))
}

fn resolve_vec3(val: &Value, user_props: &BTreeMap<String, Value>) -> Option<[f32; 3]> {
    value_to_vec3(unwrap_dynamic(val, user_props))
}

fn value_to_f32(v: &Value) -> Option<f32> {
    match v {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s.trim().parse::<f32>().ok(),
        _ => None,
    }
}

fn value_to_vec3(v: &Value) -> Option<[f32; 3]> {
    match v {
        Value::String(s) => parse_vec3_str(s),
        Value::Number(n) => {
            let f = n.as_f64()? as f32;
            Some([f, f, f])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rain_and_leaves_particle_presets_with_instance_overrides() {
        let json = r#"{
            "material": "materials/presets/rainperspective.json",
            "maxcount": 512,
            "starttime": 0,
            "emitter": [{
                "name": "sphererandom",
                "origin": "0 768 0",
                "directions": "1 0.25 1",
                "distancemax": 1024,
                "distancemin": 0,
                "rate": 400
            }],
            "initializer": [
                { "name": "lifetimerandom", "min": 0.5, "max": 0.5 },
                { "name": "colorrandom", "min": "128 255 64", "max": "255 255 255" }
            ],
            "operator": [{ "name": "movement", "gravity": "0 -100 0", "drag": 0.5 }],
            "renderer": [{ "name": "spritetrail", "length": 0.005, "maxlength": 100 }]
        }"#;
        let def = ParticleDefinition::parse_str(json).expect("parse particle json");
        assert_eq!(def.maxcount, Some(512));
        assert_eq!(def.emitter[0].name, "sphererandom");
        assert_eq!(def.emitter[0].get_f32("rate"), Some(400.0));
        let min_c = def.initializer[1].get_color_rgb("min").unwrap();
        assert!((min_c[1] - 1.0).abs() < 1e-4);
        assert!((min_c[0] - 128.0 / 255.0).abs() < 1e-3);

        let ov_val: Value = serde_json::json!({ "alpha": 0.25, "rate": 2.0, "speed": 0.5 });
        let ov = ParticleInstanceOverride::from_json(Some(&ov_val), &BTreeMap::new());
        assert!((ov.alpha - 0.25).abs() < 1e-6);
        assert!((ov.rate - 2.0).abs() < 1e-6);
        assert!((ov.speed - 0.5).abs() < 1e-6);
    }
}
