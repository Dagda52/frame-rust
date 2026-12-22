//! Tolerant `serde` deserializers for Wallpaper Engine JSON files (`scene.json`, `project.json`,
//! materials, effects, particles).
//!
//! Wallpaper Engine's editor, legacy versions, and community tools frequently serialize the same
//! logical field as different JSON types across wallpapers — e.g. a bare `f32` vs `"50.0"` vs
//! `"32.0 32.0"` vs `{"user": "...", "value": 50.0}`, `bool` vs `0`/`1` vs `{"value": true}`,
//! or `null` in place of an empty array. These helpers prevent single-field type drift from
//! failing the entire scene parse.

use std::collections::{BTreeMap, HashMap};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn unwrap_bound_value(val: &Value) -> &Value {
    match val {
        Value::Object(map) => map.get("value").unwrap_or(val),
        _ => val,
    }
}

/// Deserializes `Option<f64>` from a number, string, bound object `{"value": ...}`, or `null`.
pub fn opt_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<f64>().ok()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    })
}

/// Deserializes `Option<u64>` from an integer, float, string, bound object, or `null`.
pub fn opt_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)),
        Value::String(s) => s
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<f64>().ok())
            .filter(|f| *f >= 0.0)
            .map(|f| f.round() as u64),
        _ => None,
    })
}

/// Deserializes `u32` tolerantly, falling back to `0`.
pub fn u32_or_default<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(opt_u32(deserializer)?.unwrap_or(0))
}

/// Deserializes `i32` tolerantly, falling back to `0`.
pub fn i32_or_default<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(opt_i32(deserializer)?.unwrap_or(0))
}

/// Deserializes `usize` tolerantly, falling back to `0`.
pub fn usize_or_default<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(opt_u64(deserializer)?
        .and_then(|u| usize::try_from(u).ok())
        .unwrap_or(0))
}

/// Deserializes `bool` tolerantly, falling back to `false`.
pub fn bool_or_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(opt_bool(deserializer)?.unwrap_or(false))
}

/// Deserializes `f32` tolerantly, falling back to `0.0`.
pub fn f32_or_default<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(opt_f32(deserializer)?.unwrap_or(0.0))
}

/// Deserializes `String` tolerantly from string, number, bool, or `null` (empty string).
pub fn string_or_default<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(match raw {
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    })
}

/// Deserializes `Option<String>` tolerantly from string, number, bool, or `null`.
pub fn opt_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(match raw {
        Some(Value::String(s)) => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    })
}

/// Deserializes a `Vec<T>` element-by-element so a single malformed or future-schema entry
/// is skipped instead of failing the entire parent document. Also treats `null` as empty.
pub fn vec_lenient<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    match val {
        Value::Array(items) => Ok(items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<T>(item).ok())
            .collect()),
        other => Ok(serde_json::from_value::<T>(other).into_iter().collect()),
    }
}

/// Deserializes `Option<Vec<T>>` element-by-element, returning `None` on `null`.
pub fn opt_vec_lenient<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    match val {
        Value::Array(items) => Ok(Some(
            items
                .into_iter()
                .filter_map(|item| serde_json::from_value::<T>(item).ok())
                .collect(),
        )),
        _ => Ok(None),
    }
}

/// Deserializes `Vec<Option<String>>` (e.g. material `textures` slots) tolerating `null`
/// arrays and non-string entries without failing.
pub fn vec_opt_string<'de, D>(deserializer: D) -> Result<Vec<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(Value::Array(items)) = raw else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .map(|v| match v {
            Value::String(s) if !s.is_empty() => Some(s),
            _ => None,
        })
        .collect())
}

/// Deserializes a `HashMap<String, T>` entry-by-entry so `null` or a single malformed
/// property/entry never fails the whole document.
pub fn hashmap_lenient<'de, D, T>(deserializer: D) -> Result<HashMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(Value::Object(map)) = raw else {
        return Ok(HashMap::new());
    };
    let mut out = HashMap::with_capacity(map.len());
    for (k, v) in map {
        if let Ok(parsed) = serde_json::from_value::<T>(v) {
            out.insert(k, parsed);
        }
    }
    Ok(out)
}

/// Deserializes a `BTreeMap<String, T>` entry-by-entry, treating `null` or non-object as empty.
pub fn btreemap_lenient<'de, D, T>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(Value::Object(map)) = raw else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for (k, v) in map {
        if let Ok(parsed) = serde_json::from_value::<T>(v) {
            out.insert(k, parsed);
        }
    }
    Ok(out)
}

/// Deserializes `Option<f32>` from a number, string (`"50"` or `"32 16"`), bound object
/// `{"value": ...}`, or `null` (falling back to `None` instead of failing).
pub fn opt_f32<'de, D>(deserializer: D) -> Result<Option<f32>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<f32>().ok()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    })
}

/// Deserializes `Option<u32>` from an integer, float, string, bound object `{"value": ...}`, or `null`.
pub fn opt_u32<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Number(n) => n
            .as_u64()
            .and_then(|u| u32::try_from(u).ok())
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u32)),
        Value::String(s) => s
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<f64>().ok())
            .filter(|f| *f >= 0.0)
            .map(|f| f.round() as u32),
        _ => None,
    })
}

/// Deserializes `Option<i32>` from an integer, float, string, bound object `{"value": ...}`, or `null`.
pub fn opt_i32<'de, D>(deserializer: D) -> Result<Option<i32>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Number(n) => n
            .as_i64()
            .and_then(|i| i32::try_from(i).ok())
            .or_else(|| n.as_f64().map(|f| f.round() as i32)),
        Value::String(s) => s
            .split_whitespace()
            .next()
            .and_then(|first| first.parse::<f64>().ok())
            .map(|f| f.round() as i32),
        _ => None,
    })
}

/// Deserializes `Option<bool>` from a bool, integer (`0`/`1`), `"true"`/`"false"`, bound object
/// `{"value": ...}`, or `null`.
pub fn opt_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(None);
    };
    let inner = unwrap_bound_value(&val);
    Ok(match inner {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|f| f != 0.0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" | "" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

/// Deserializes any `T`, treating JSON `null` as its default value.
pub fn default_or_null<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Deserializes a `Vec<T>`, treating JSON `null` as an empty vector.
pub fn vec_or_null<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Deserializes a `Vec<String>` from an array of strings, a single string, or `null`.
pub fn vec_string_or_single<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    Ok(match val {
        Value::Array(arr) => arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Value::String(s) if !s.is_empty() => vec![s],
        _ => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Sample {
        #[serde(default, deserialize_with = "opt_f32")]
        a: Option<f32>,
        #[serde(default, deserialize_with = "opt_bool")]
        b: Option<bool>,
        #[serde(default, deserialize_with = "opt_u32")]
        c: Option<u32>,
        #[serde(default, deserialize_with = "vec_string_or_single")]
        d: Vec<String>,
        #[serde(default, deserialize_with = "vec_or_null")]
        e: Vec<i32>,
    }

    #[test]
    fn tolerates_bound_objects_strings_and_null_arrays() {
        let s: Sample = serde_json::from_str(
            r#"{
                "a": {"user": "p", "value": "32.5 16.0"},
                "b": {"user": "flag", "value": 1},
                "c": "4.0",
                "d": "sounds/rain.mp3",
                "e": null
            }"#,
        )
        .unwrap();
        assert_eq!(s.a, Some(32.5));
        assert_eq!(s.b, Some(true));
        assert_eq!(s.c, Some(4));
        assert_eq!(s.d, vec!["sounds/rain.mp3"]);
        assert!(s.e.is_empty());
    }

    #[test]
    fn isolates_malformed_scene_objects_and_handles_jsonc_project_and_scene() {
        let raw_scene = "\u{feff}{\n  // Workshop comment\n  \"general\": { \"orthogonalprojection\": { \"width\": \"1920\", \"height\": 1080.0, }, },\n  \"objects\": [\n    { \"id\": 1, \"name\": \"Valid\", \"image\": \"models/bg.json\", },\n    \"completely_alien_future_node\",\n  ],\n}";
        let doc = crate::SceneDocument::parse_str(raw_scene)
            .expect("JSONC scene with malformed object must still parse");
        assert_eq!(doc.objects.len(), 1);
        assert_eq!(doc.objects[0].name, "Valid");
        let ortho = doc.general.orthogonalprojection.unwrap();
        assert_eq!((ortho.width, ortho.height), (1920, 1080));

        let raw_proj = "\u{feff}{\n  /* trailing comma + type drift */\n  \"title\": \"Test\",\n  \"type\": \"Scene\",\n  \"tags\": null,\n  \"general\": {\n    \"supportsaudioprocessing\": 1,\n    \"properties\": {\n      \"speed\": { \"order\": \"10\", \"text\": null, \"type\": \"slider\", \"min\": \"0.1\", \"max\": 5, \"options\": null, },\n    },\n  },\n}";
        let proj = crate::WallpaperProject::parse_str(raw_proj)
            .expect("JSONC project.json with type drift must parse");
        assert!(proj.general.supportsaudioprocessing);
        assert_eq!(proj.general.properties["speed"].order, 10);
        assert_eq!(proj.general.properties["speed"].min, Some(0.1));
    }
}
