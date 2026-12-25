//! Clean-room `serde` data model for Wallpaper Engine `models/*.json` and `materials/*.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Parsed `models/*.json` definition referenced by an image/model scene object.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ModelDefinition {
    /// Relative path to `materials/*.json`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub material: Option<String>,
    /// Optional `.mdl` puppet mesh path.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub puppet: Option<String>,
    /// Auto-size flag from texture dimensions.
    #[serde(default, deserialize_with = "crate::flex::opt_bool")]
    pub autosize: Option<bool>,
    /// Explicit model width.
    #[serde(default, deserialize_with = "crate::flex::opt_f64")]
    pub width: Option<f64>,
    /// Explicit model height.
    #[serde(default, deserialize_with = "crate::flex::opt_f64")]
    pub height: Option<f64>,
    /// Fullscreen model quad flag (e.g. `models/cloudsbg.json`).
    #[serde(default, deserialize_with = "crate::flex::opt_bool")]
    pub fullscreen: Option<bool>,
    /// Optional cropping/padding flags.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub cropoffset: Option<String>,
    /// All unmodeled JSON fields (never silently discarded).
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

impl ModelDefinition {
    /// Parses a model JSON document from a string slice (with JSONC tolerance).
    pub fn parse_str(json: &str) -> std::result::Result<Self, serde_json::Error> {
        let clean = crate::jsonc::sanitize_jsonc(json);
        serde_json::from_str(&clean)
    }

    /// Appends every unknown field path under `prefix` into `out`.
    pub fn collect_unknown_fields(&self, prefix: &str, out: &mut Vec<String>) {
        for key in self.unknown_fields.keys() {
            out.push(format!("{prefix}.{key}"));
        }
    }
}

/// Parsed `materials/*.json` definition containing one or more render passes.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MaterialDefinition {
    /// Ordered render passes for this material.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub passes: Vec<MaterialPass>,
    /// All unmodeled top-level fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

impl MaterialDefinition {
    /// Parses a material JSON document from a string slice (tolerating JSONC comments & trailing commas).
    pub fn parse_str(json: &str) -> std::result::Result<Self, serde_json::Error> {
        let cleaned = crate::jsonc::sanitize_jsonc(json);
        serde_json::from_str(&cleaned)
    }

    /// Appends every unknown field path under `prefix` into `out`.
    pub fn collect_unknown_fields(&self, prefix: &str, out: &mut Vec<String>) {
        for key in self.unknown_fields.keys() {
            out.push(format!("{prefix}.{key}"));
        }
        for (idx, pass) in self.passes.iter().enumerate() {
            pass.collect_unknown_fields(&format!("{prefix}.passes[{idx}]"), out);
        }
    }
}

/// A single shader pass inside `materials/*.json`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MaterialPass {
    /// Blend mode (`normal`, `additive`, `translucent`, `multiply`, `screen`, ...).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub blending: Option<String>,
    /// Optional alpha-channel write toggle (`"disabled"` -> `ColorWrites::COLOR`).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub alphawriting: Option<String>,
    /// Face culling mode (`nocull`, `normal`, ...).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub cullmode: Option<String>,
    /// Depth test mode (`disabled`, `enabled`, ...).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub depthtest: Option<String>,
    /// Depth write mode (`disabled`, `enabled`, ...).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub depthwrite: Option<String>,
    /// Shader base name (e.g. `"genericimage2"`, `"effects/waterwaves"`).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub shader: Option<String>,
    /// Bound texture slots (`textures[0]` = `g_Texture0`, etc.; `None` for empty slots).
    #[serde(default, deserialize_with = "crate::flex::vec_opt_string")]
    pub textures: Vec<Option<String>>,
    /// Shader preprocessor combo toggles (`#define NAME VALUE`).
    #[serde(default, deserialize_with = "crate::flex::btreemap_lenient")]
    pub combos: BTreeMap<String, Value>,
    /// Uniform constant overrides.
    #[serde(default, deserialize_with = "crate::flex::btreemap_lenient")]
    pub constantshadervalues: BTreeMap<String, Value>,
    /// Mapping from shader material key -> `project.json` user property key.
    #[serde(default, deserialize_with = "crate::flex::btreemap_lenient")]
    pub usershadervalues: BTreeMap<String, String>,
    /// Optional render target output name.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub target: Option<String>,
    /// All unmodeled pass fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

impl MaterialPass {
    /// Appends every unknown field path under `prefix` into `out`.
    pub fn collect_unknown_fields(&self, prefix: &str, out: &mut Vec<String>) {
        for key in self.unknown_fields.keys() {
            out.push(format!("{prefix}.{key}"));
        }
    }
}

/// Parsed `effects/<name>/effect.json` multi-pass shader effect graph.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EffectDefinition {
    /// Format version integer.
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub version: Option<u32>,
    /// Display name or localization key.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub name: Option<String>,
    /// Ordered effect shader passes.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub passes: Vec<EffectPassSpec>,
    /// Named offscreen render targets (`_rt_*`) allocated for this effect.
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub fbos: Vec<EffectFboSpec>,
    /// Optional replacement key.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub replacementkey: Option<String>,
    /// Optional dependency paths.
    #[serde(default, deserialize_with = "crate::flex::vec_string_or_single")]
    pub dependencies: Vec<String>,
    /// All unmodeled effect fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

impl EffectDefinition {
    /// Parses an `effect.json` string (with JSONC tolerance).
    pub fn parse_str(json: &str) -> std::result::Result<Self, serde_json::Error> {
        let clean = crate::jsonc::sanitize_jsonc(json);
        serde_json::from_str(&clean)
    }
}

/// One pass inside `effect.json`'s `passes[]` array.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EffectPassSpec {
    /// Path to `materials/effects/*.json`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub material: Option<String>,
    /// Optional named FBO output target (e.g. `"_rt_HalfCompoBuffer1"`); `None` writes to layer output.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub target: Option<String>,
    /// Explicit texture slot bindings (`previous` or named `_rt_*` FBOs).
    #[serde(default, deserialize_with = "crate::flex::vec_lenient")]
    pub bind: Vec<EffectPassBind>,
    /// Optional combo overrides.
    #[serde(default, deserialize_with = "crate::flex::btreemap_lenient")]
    pub combos: BTreeMap<String, Value>,
    /// Optional uniform constant overrides.
    #[serde(default, deserialize_with = "crate::flex::btreemap_lenient")]
    pub constantshadervalues: BTreeMap<String, Value>,
    /// Optional texture overrides.
    #[serde(default, deserialize_with = "crate::flex::vec_opt_string")]
    pub textures: Vec<Option<String>>,
    /// Optional command (`copy` etc.).
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub command: Option<String>,
    /// Optional source FBO for `command: "copy"`.
    #[serde(default, deserialize_with = "crate::flex::opt_string")]
    pub source: Option<String>,
    /// All unmodeled pass fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

/// Texture binding entry inside `effect.json`'s `passes[i].bind[]`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EffectPassBind {
    /// Source texture/FBO name (`"previous"` or `"_rt_..."`).
    #[serde(default, deserialize_with = "crate::flex::string_or_default")]
    pub name: String,
    /// Target sampler slot index (`0` -> `g_Texture0`, `1` -> `g_Texture1`, ...).
    #[serde(default, deserialize_with = "crate::flex::usize_or_default")]
    pub index: usize,
}

/// Intermediate offscreen framebuffer declaration inside `effect.json`'s `fbos[]`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct EffectFboSpec {
    /// Logical FBO name (e.g. `"_rt_HalfCompoBuffer1"`).
    #[serde(default, deserialize_with = "crate::flex::string_or_default")]
    pub name: String,
    /// Resolution divisor relative to layer size (`2` = half width & height, `4` = quarter, `1` = full).
    #[serde(default, deserialize_with = "crate::flex::opt_f32")]
    pub scale: Option<f32>,
    /// Optional target maximum dimension in pixels (e.g. `512` for `cursorripple` simulation buffers).
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub fit: Option<u32>,
    /// Exact width in pixels, whatever the size of the layer (e.g. `256` for the tile of `glitter`).
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub width: Option<u32>,
    /// Exact height in pixels.
    #[serde(default, deserialize_with = "crate::flex::opt_u32")]
    pub height: Option<u32>,
    /// `"repeat"` for a tile that is sampled past its edges.
    #[serde(default)]
    pub uvs: Option<String>,
    /// Pixel format hint (e.g. `"rgba_backbuffer"`, `"rgba8888"`, `"rgba16161616f"`).
    #[serde(default)]
    pub format: Option<String>,
    /// Whether this FBO is unique/persistent across frames (e.g. fluid simulation / ripples).
    #[serde(default)]
    pub unique: Option<bool>,
    /// All unmodeled FBO fields.
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_pass_effect_json_with_fbos_and_binds() {
        let json = r#"{
            "version": 1,
            "name": "shine",
            "passes": [
                {
                    "material": "materials/effects/shine_downsample2.json",
                    "target": "_rt_HalfCompoBuffer1",
                    "bind": [{ "name": "previous", "index": 0 }]
                },
                {
                    "material": "materials/effects/shine_combine.json",
                    "bind": [
                        { "name": "_rt_HalfCompoBuffer1", "index": 0 },
                        { "name": "previous", "index": 1 }
                    ]
                }
            ],
            "fbos": [
                { "name": "_rt_HalfCompoBuffer1", "scale": 2, "format": "rgba_backbuffer" }
            ]
        }"#;
        let eff = EffectDefinition::parse_str(json).expect("parse effect.json");
        assert_eq!(eff.passes.len(), 2);
        assert_eq!(
            eff.passes[0].target.as_deref(),
            Some("_rt_HalfCompoBuffer1")
        );
        assert_eq!(eff.passes[1].bind.len(), 2);
        assert_eq!(eff.passes[1].bind[1].name, "previous");
        assert_eq!(eff.passes[1].bind[1].index, 1);
        assert_eq!(eff.fbos.len(), 1);
        assert_eq!(eff.fbos[0].scale, Some(2.0));
    }

    #[test]
    fn parses_the_repeating_tile_of_an_effect() {
        let json = r#"{ "passes": [], "fbos": [
            { "name": "_rt_Tiles", "width": 256, "height": 256, "format": "r8", "uvs": "repeat" },
            { "name": "_rt_Whole", "scale": 1 }
        ] }"#;
        let eff: EffectDefinition = serde_json::from_str(json).unwrap();
        let [tile, whole] = eff.fbos.as_slice() else {
            panic!("two targets")
        };
        assert_eq!((tile.width, tile.height), (Some(256), Some(256)));
        assert_eq!(tile.uvs.as_deref(), Some("repeat"));
        assert_eq!((whole.width, whole.height, &whole.uvs), (None, None, &None));
    }

    #[test]
    fn parses_material_json_with_jsonc_line_comments() {
        let jsonc = r#"{
            "passes": [
                {
                    "blending": "translucent", // trailing comment
                    "shader": "glass",
                    // full line comment
                    "textures": ["http://example.invalid/keep_url_slashes"]
                }
            ]
        }"#;
        let mat = MaterialDefinition::parse_str(jsonc).expect("parse JSONC material");
        assert_eq!(mat.passes.len(), 1);
        assert_eq!(mat.passes[0].shader.as_deref(), Some("glass"));
        assert_eq!(
            mat.passes[0].textures[0].as_deref(),
            Some("http://example.invalid/keep_url_slashes")
        );
    }
}
