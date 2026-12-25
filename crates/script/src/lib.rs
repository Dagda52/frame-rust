//! Clean-room Wallpaper Engine SceneScript JavaScript runtime powered by `rquickjs` (QuickJS-NG).
//!
//! Each scripted property compiles into an isolated closure factory so `scriptProperties` and
//! module-level state never collide across properties, while sharing one lightweight QuickJS
//! `Runtime` + `Context` per scene with strict memory (`32 MiB`), stack (`512 KiB`), and
//! per-call execution deadline (`50 ms`) guards.

mod module;
mod preamble;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use frame_audio::{AudioSpectrumSnapshot, MediaMetadataSnapshot};
use rquickjs::{Context, Function, Object, Runtime, Value as JsValue};
use serde_json::Value as JsonValue;

use crate::preamble::{PREAMBLE_JS, wrap_scenescript_factory};

/// Maximum QuickJS heap per scene (`32 MiB`).
const SCRIPT_MEMORY_LIMIT_BYTES: usize = 32 * 1024 * 1024;
/// Maximum QuickJS call stack (`512 KiB`).
const SCRIPT_STACK_LIMIT_BYTES: usize = 512 * 1024;
/// Maximum wall-clock execution time for any single script compilation or `update()` call.
const SCRIPT_CALL_TIMEOUT_MS: u64 = 50;

/// Errors returned while initializing the SceneScript runtime or compiling a script.
#[derive(Debug)]
pub enum ScriptError {
    /// QuickJS runtime/context initialization failed.
    RuntimeInit(String),
    /// Script source failed to parse, compile, or instantiate.
    Compile {
        /// Human-readable property label (e.g. `"Clock.text"`).
        label: String,
        /// Underlying JS error message.
        message: String,
    },
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RuntimeInit(msg) => write!(f, "SceneScript runtime init failed: {msg}"),
            Self::Compile { label, message } => {
                write!(f, "SceneScript compile failed for `{label}`: {message}")
            }
        }
    }
}

impl std::error::Error for ScriptError {}

/// Typed property value exchanged between Rust scene state and JavaScript SceneScript functions.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptValue {
    /// Scalar floating-point value (alpha, blend, brightness, pointsize, etc.).
    Float(f32),
    /// Boolean value (`visible`, etc.).
    Bool(bool),
    /// UTF-8 text string (`text`, etc.).
    String(String),
    /// 2D vector (`Vec2`).
    Vec2([f32; 2]),
    /// 3D vector or RGB color (`Vec3`).
    Vec3([f32; 3]),
}

/// Separates a layer's name from the number that tells it apart from others with the same name.
pub const LAYER_KEY_SEPARATOR: char = '\u{1}';

/// Timeline animation that scripts can play, pause and move with `getAnimation()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptTimeline {
    /// Object it belongs to: the unique name of a layer, or the key of one of its effects.
    pub owner: String,
    /// Unique name of the layer it is in.
    pub layer: String,
    /// Property it animates.
    pub property: String,
    /// Name given in the editor, if any.
    pub name: String,
    /// Frames per second.
    pub fps: f32,
    /// Frames until it ends or repeats.
    pub length: f32,
    /// `"loop"`, `"mirror"` or `"single"`.
    pub mode: &'static str,
    /// Whether it waits for a script.
    pub starts_paused: bool,
    /// Number of the timeline it is linked to, or its own.
    pub leader: usize,
    /// Frame and name of each event that scripts are told of (`animationEvent()`).
    pub events: Vec<(f32, String)>,
}

/// What a script is attached to. Decides its `thisObject`, and which timeline `getAnimation()`
/// returns when called without a name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScriptTarget<'a> {
    /// [`ScriptTimeline::owner`] of the object.
    pub owner: &'a str,
    /// Property the script computes.
    pub property: &'a str,
    /// The effect whose visibility it controls.
    pub effect: Option<ScriptedEffect>,
}

/// An effect whose visibility is controlled by a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptedEffect(usize);

/// Layer metadata exposed to SceneScript via `thisLayer`.
#[derive(Debug, Clone)]
pub struct ScriptLayerInfo {
    /// Unique layer name. Scripts see the part before [`LAYER_KEY_SEPARATOR`] (`thisLayer.name`).
    pub name: String,
    /// Layer origin (`thisLayer.origin`).
    pub origin: [f32; 3],
    /// Layer scale (`thisLayer.scale`).
    pub scale: [f32; 3],
    /// Layer Euler angles (`thisLayer.angles`).
    pub angles: [f32; 3],
    /// Layer alpha (`thisLayer.alpha`).
    pub alpha: f32,
    /// Layer visibility (`thisLayer.visible`).
    pub visible: bool,
    /// Layer tint RGB (`thisLayer.color`).
    pub color: [f32; 3],
    /// Optional layer text (`thisLayer.text`).
    pub text: String,
    /// Optional explicit spritesheet frame set via `thisLayer.getTextureAnimation().setFrame(idx)`.
    pub tex_frame: Option<usize>,
    /// Point of the layer that sits on its origin (`thisLayer.alignment`, e.g. `"bottom"`).
    pub alignment: Option<String>,
    /// Whether it gets the events of the cursor (`thisLayer.solid`).
    pub solid: bool,
    /// Name of each effect and whether it is shown, if they are known (`thisLayer.getEffect()`).
    pub effects: Option<Vec<(String, bool)>>,
}

/// A layer with a puppet, for `thisLayer.getAnimationLayer()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptPuppet {
    /// Unique name of the layer.
    pub layer: String,
    /// Name and parent of each bone.
    pub bones: Vec<(String, i32)>,
    /// Animations that the puppet has.
    pub clips: Vec<ScriptClip>,
    /// Animation layers of the scene that play them.
    pub animations: Vec<ScriptAnimationLayer>,
}

/// Where the bones of a puppet are in a frame, for `thisLayer.getBoneTransform()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptPose<'a> {
    /// Unique name of the layer.
    pub layer: &'a str,
    /// Column-major transform of the layer in the scene.
    pub place: [f32; 16],
    /// Transform of each bone from its parent.
    pub bones: Vec<[f32; 16]>,
}

/// An animation of a puppet.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptClip {
    /// Number that the scene knows it by.
    pub id: u32,
    /// Name given in the editor.
    pub name: String,
    /// Frames per second.
    pub fps: f32,
    /// Frames until it ends or repeats.
    pub length: f32,
    /// `"loop"`, `"mirror"` or `"single"`.
    pub mode: &'static str,
}

/// An animation layer as the scene describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptAnimationLayer {
    /// Number of the entry of `animationlayers`.
    pub source: usize,
    /// [`ScriptClip::id`] of what it plays.
    pub clip: u32,
    /// Name given in the editor.
    pub name: String,
    /// Speed, relative to the one of the clip.
    pub rate: f32,
    /// How much it counts, up to 1.
    pub blend: f32,
    /// Whether it is applied and advances.
    pub visible: bool,
    /// Whether it adds to the layers before it instead of replacing them.
    pub additive: bool,
}

/// How an animation layer plays, once a script has changed any of them.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptAnimation {
    /// [`ScriptAnimationLayer::source`], unless a script added it.
    pub source: Option<usize>,
    /// [`ScriptClip::id`] of what it plays.
    pub clip: u32,
    /// Whether it adds to the layers before it instead of replacing them.
    pub additive: bool,
    /// Whether a script controls it. If not, it goes on as the scene says.
    pub controlled: bool,
    /// Whether it is applied.
    pub visible: bool,
    /// How much it counts, if a script decides it.
    pub blend: Option<f32>,
    /// Frame where it was at `since`, before wrapping it to the length.
    pub frame: f32,
    /// Frames that it advances in a second.
    pub speed: f32,
    /// Time of the scene in seconds.
    pub since: f32,
    /// Whether it ends at the last frame, whatever its clip says.
    pub once: bool,
    /// Seconds that it takes to appear and to vanish.
    pub fades: [f32; 2],
}

impl ScriptAnimation {
    fn from_json(value: &JsonValue) -> Option<Self> {
        let number = |member: &str| Some(value.get(member)?.as_f64()? as f32);
        let flag = |member: &str| value.get(member).and_then(JsonValue::as_bool);
        Some(Self {
            source: value.get("source")?.as_u64().map(|source| source as usize),
            clip: value.get("clip")?.as_u64()? as u32,
            additive: flag("additive")?,
            controlled: flag("controlled")?,
            visible: flag("visible")?,
            blend: number("blend"),
            frame: number("frame")?,
            speed: number("speed")?,
            since: number("since")?,
            once: flag("once")?,
            fades: [number("fadeIn")?, number("fadeOut")?],
        })
    }
}

/// How the layers of a scene follow the cursor. Scripts can change it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScriptParallax {
    /// Whether they move at all.
    pub enabled: bool,
    /// How much they move.
    pub amount: f32,
    /// Seconds that they lag behind.
    pub delay: f32,
    /// How much of the movement is due to the cursor.
    pub mouse_influence: f32,
}

/// Properties of a layer that scripts have changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptLayerChanges {
    /// New position relative to the parent layer.
    pub origin: Option<[f32; 3]>,
    /// New scale.
    pub scale: Option<[f32; 3]>,
    /// New Euler angles in degrees.
    pub angles: Option<[f32; 3]>,
    /// New opacity.
    pub alpha: Option<f32>,
    /// New visibility of the layer itself.
    pub visible: Option<bool>,
    /// New color.
    pub color: Option<[f32; 3]>,
    /// New text.
    pub text: Option<String>,
    /// Frame of the texture animation to show.
    pub tex_frame: Option<usize>,
    /// New alignment.
    pub alignment: Option<String>,
    /// Whether it gets the events of the cursor from now on.
    pub solid: Option<bool>,
    /// Whether each effect is shown.
    pub effects: Option<Vec<bool>>,
    /// The animation layers of its puppet, in the order they are applied.
    pub animations: Option<Vec<ScriptAnimation>>,
}

impl ScriptLayerChanges {
    /// Adds later changes, which count more than these.
    pub fn update(&mut self, newer: Self) {
        self.origin = newer.origin.or(self.origin);
        self.scale = newer.scale.or(self.scale);
        self.angles = newer.angles.or(self.angles);
        self.alpha = newer.alpha.or(self.alpha);
        self.visible = newer.visible.or(self.visible);
        self.color = newer.color.or(self.color);
        self.text = newer.text.or(self.text.take());
        self.tex_frame = newer.tex_frame.or(self.tex_frame);
        self.alignment = newer.alignment.or(self.alignment.take());
        self.solid = newer.solid.or(self.solid);
        self.effects = newer.effects.or(self.effects.take());
        self.animations = newer.animations.or(self.animations.take());
    }
}

impl Default for ScriptLayerInfo {
    fn default() -> Self {
        Self {
            name: String::new(),
            origin: [0.0; 3],
            scale: [1.0; 3],
            angles: [0.0; 3],
            alpha: 1.0,
            visible: true,
            color: [1.0; 3],
            text: String::new(),
            tex_frame: None,
            alignment: None,
            solid: true,
            effects: None,
        }
    }
}

/// Dynamic layer lifecycle operations emitted by SceneScript (`thisScene.createLayer` /
/// `destroyLayer` / `sortLayer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptLayerOp {
    /// Spawn a new dynamic layer from a pre-registered asset path (`models/*.json` or `particles/*.json`).
    Create {
        /// Unique synthetic layer name (e.g. `"__dyn_1"`).
        name: String,
        /// Relative asset path passed to `thisScene.createLayer(...)`.
        asset: String,
    },
    /// Destroy a previously spawned dynamic layer by name.
    Destroy {
        /// Synthetic layer name to remove.
        name: String,
    },
    /// Reposition a dynamic layer at a specific scene z-order index.
    Sort {
        /// Synthetic layer name to sort.
        name: String,
        /// Target scene layer index (from `thisScene.getLayerIndex`).
        index: usize,
    },
}

/// What a script asked a sound layer to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptSoundOp {
    /// `layer.play()`.
    Play(String),
    /// `layer.stop()`.
    Stop(String),
    /// `layer.pause()`.
    Pause(String),
    /// `layer.volume = v` (`0.0..=1.0`).
    Volume(String, f32),
}

/// Queued runtime scene mutations (dynamic layer ops and sound layer controls).
#[derive(Debug, Clone, Default)]
pub struct SceneScriptOps {
    /// Ordered dynamic layer create/destroy/sort commands.
    pub layer_ops: Vec<ScriptLayerOp>,
    /// Sound layer controls, in the order the scripts called them.
    pub sound_ops: Vec<ScriptSoundOp>,
    /// The static camera, if a script changed it.
    pub camera: Option<ScriptCamera>,
    /// The parallax of the scene, if a script changed it.
    pub parallax: Option<ScriptParallax>,
    /// Every layer whose bones scripts have read, if there are new ones. [`ScriptPose`] says where
    /// the bones are.
    pub read_puppets: Option<Vec<String>>,
}

/// What the cursor does to a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorEvent {
    /// The button is pressed over it.
    Down,
    /// The button is released over it, or was pressed over it.
    Up,
    /// The button is pressed and released over it.
    Click,
    /// The cursor moves over it, or anywhere while the button that was pressed over it is down.
    Move,
    /// The cursor enters its bounds.
    Enter,
    /// The cursor leaves its bounds.
    Leave,
}

impl CursorEvent {
    const fn name(self) -> &'static str {
        match self {
            Self::Down => "cursorDown",
            Self::Up => "cursorUp",
            Self::Click => "cursorClick",
            Self::Move => "cursorMove",
            Self::Enter => "cursorEnter",
            Self::Leave => "cursorLeave",
        }
    }
}

/// A layer that a cursor event is for.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorHit {
    /// Unique name of the layer.
    pub layer: String,
    /// Position of the cursor from the top left corner of the layer, in its own units.
    pub local: [f32; 2],
}

/// Whether a script hides the names it uses. Obfuscators replace the names of its variables with
/// `_0x` and a number, and write the rest in a way that a search does not find.
#[must_use]
pub fn is_obfuscated(source: &str) -> bool {
    source.matches("_0x").nth(9).is_some()
}

/// The static camera of a scene: its view while no camera layer is active.
///
/// In a 2D scene `eye` is how far the view is from the center of the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScriptCamera {
    /// Position of the camera.
    pub eye: [f32; 3],
    /// Point the camera looks at.
    pub center: [f32; 3],
    /// Direction that points upwards from the camera.
    pub up: [f32; 3],
    /// Relative zoom of a 2D scene.
    pub zoom: f32,
}

impl ScriptParallax {
    fn from_json(settings: &JsonValue) -> Option<Self> {
        let number = |member: &str| Some(settings.get(member)?.as_f64()? as f32);
        Some(Self {
            enabled: settings.get("cameraparallax")?.as_bool()?,
            amount: number("cameraparallaxamount")?,
            delay: number("cameraparallaxdelay")?,
            mouse_influence: number("cameraparallaxmouseinfluence")?,
        })
    }
}

impl ScriptCamera {
    fn from_json(value: &JsonValue) -> Option<Self> {
        let point = |member: &str| {
            let mut axes = value.get(member)?.as_array()?.iter().map(JsonValue::as_f64);
            Some([axes.next()??, axes.next()??, axes.next()??].map(|axis| axis as f32))
        };
        Some(Self {
            eye: point("eye")?,
            center: point("center")?,
            up: point("up")?,
            zoom: value.get("zoom")?.as_f64()? as f32,
        })
    }
}

/// Opaque handle to a compiled SceneScript property instance inside [`SceneScriptEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScriptHandle(usize);

struct CompiledScriptMeta {
    label: String,
    faulted: bool,
    /// Whether the script exports `update`. Many only react to events.
    has_update: bool,
    /// What `init()` receives, until it runs.
    waiting: Option<ScriptValue>,
    /// What `init()` returned, if it did, until the property takes it.
    started: Option<ScriptValue>,
}

/// Shared QuickJS-NG SceneScript host for one loaded Wallpaper Engine scene.
pub struct SceneScriptEngine {
    _runtime: Runtime,
    context: Context,
    epoch: Instant,
    deadline_ns: Arc<AtomicU64>,
    scripts: Vec<CompiledScriptMeta>,
    uses_audio: bool,
    uses_media: bool,
    has_cursor_handlers: bool,
    sent_silent_audio: bool,
    /// Media the scripts already know about.
    last_media: Option<MediaMetadataSnapshot>,
    timeline_count: usize,
    effect_count: usize,
    /// Whether scripts wait for [`Self::start_scripts`] to run `init()`.
    holds_scripts: bool,
    /// Whether the scene is still loading, from `hold_scripts` until `start_scripts` is done.
    loading: bool,
}

impl SceneScriptEngine {
    /// Creates a sandboxed SceneScript engine configured with the scene's canvas size
    /// and resolved `project.json` user properties.
    pub fn new(
        canvas_size: (u32, u32),
        user_props: &BTreeMap<String, JsonValue>,
    ) -> Result<Self, ScriptError> {
        let runtime =
            Runtime::new().map_err(|e| ScriptError::RuntimeInit(format!("Runtime::new: {e}")))?;
        runtime.set_memory_limit(SCRIPT_MEMORY_LIMIT_BYTES);
        runtime.set_max_stack_size(SCRIPT_STACK_LIMIT_BYTES);
        runtime.set_gc_threshold(256 * 1024);

        let epoch = Instant::now();
        let deadline_ns = Arc::new(AtomicU64::new(0));
        let deadline_for_cb = Arc::clone(&deadline_ns);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let limit = deadline_for_cb.load(Ordering::Relaxed);
            if limit == 0 {
                return false;
            }
            let elapsed = epoch.elapsed().as_nanos() as u64;
            elapsed >= limit
        })));

        let context = Context::full(&runtime)
            .map_err(|e| ScriptError::RuntimeInit(format!("Context::full: {e}")))?;

        let user_props_json = serde_json::to_string(user_props).unwrap_or_else(|_| "{}".into());

        let engine = Self {
            _runtime: runtime,
            context,
            epoch,
            deadline_ns,
            scripts: Vec::new(),
            uses_audio: false,
            uses_media: false,
            has_cursor_handlers: false,
            sent_silent_audio: true,
            last_media: None,
            timeline_count: 0,
            effect_count: 0,
            holds_scripts: false,
            loading: false,
        };

        // Evaluate our own static trusted `PREAMBLE_JS` without the 50 ms untrusted-script
        // interrupt deadline so engine startup never flakes on loaded CPUs or slow laptops.
        engine.context.with(|ctx| {
            ctx.eval::<(), _>(PREAMBLE_JS)
                .map_err(|e| ScriptError::RuntimeInit(format!("preamble eval: {e}")))?;
            let init_canvas = format!(
                "globalThis.engine.canvasSize = new Vec2({}, {});\
                 globalThis.engine.screenResolution = new Vec2({}, {});\
                 globalThis.engine.userProperties = {};",
                canvas_size.0, canvas_size.1, canvas_size.0, canvas_size.1, user_props_json
            );
            ctx.eval::<(), _>(init_canvas)
                .map_err(|e| ScriptError::RuntimeInit(format!("engine globals init: {e}")))?;
            Ok(())
        })?;

        Ok(engine)
    }

    /// Returns `true` if any compiled SceneScript registered an audio spectrum buffer
    /// via `engine.registerAudioBuffers(...)`.
    #[must_use]
    pub const fn uses_audio(&self) -> bool {
        self.uses_audio
    }

    /// Returns `true` if any compiled SceneScript listens to media events.
    #[must_use]
    pub const fn uses_media(&self) -> bool {
        self.uses_media
    }

    /// Triggers an immediate QuickJS garbage collection cycle to reclaim temporary
    /// heap allocations after scene load or when playback pauses.
    pub fn run_gc(&self) {
        self._runtime.run_gc();
    }

    /// Returns `true` if any compiled SceneScript exports cursor interaction callbacks
    /// (`cursorDown`, `cursorUp`, `cursorClick`, or `cursorMove`).
    #[must_use]
    pub const fn has_cursor_handlers(&self) -> bool {
        self.has_cursor_handlers
    }

    /// Registers or refreshes a scene layer's metadata in `thisScene.getLayer(name)`.
    pub fn register_layer_snapshot(&mut self, info: &ScriptLayerInfo, parent: Option<&str>) {
        let layer_json = layer_info_to_json(info, parent);
        let _ = self.with_timeout(|ctx| {
            let reg: Function = ctx
                .globals()
                .get("__weRegisterLayer")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            let data: JsValue = ctx
                .eval(format!("({layer_json})"))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            reg.call::<_, JsValue>((data,))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            Ok(())
        });
    }

    /// Tells scripts the scene's draw order, which `thisScene.getLayerIndex` and `sortLayer` use.
    pub fn set_layer_order<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        let names = JsonValue::from_iter(names).to_string();
        let _ = self.with_timeout(|ctx| {
            ctx.eval::<(), _>(format!("globalThis.__weLayerOrder = {names};"))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Tells scripts the values that timelines gave to a layer. Only the ones that can be animated.
    pub fn set_layer_values(&mut self, name: &str, values: &ScriptLayerChanges) {
        let mut json = serde_json::Map::new();
        let points = [
            ("origin", values.origin),
            ("scale", values.scale),
            ("angles", values.angles),
            ("color", values.color),
        ];
        for (property, value) in points {
            if let Some(value) = value {
                json.insert(property.to_string(), value.to_vec().into());
            }
        }
        if let Some(alpha) = values.alpha {
            json.insert("alpha".to_string(), alpha.into());
        }
        if let Some(visible) = values.visible {
            json.insert("visible".to_string(), visible.into());
        }
        let json = JsonValue::Object(json).to_string();
        let name = name.to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetLayerValues")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((name, json))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Sets the static camera that `thisScene.getCameraTransforms()` returns.
    pub fn set_camera(&mut self, camera: &ScriptCamera) {
        let json = serde_json::json!({
            "eye": camera.eye,
            "center": camera.center,
            "up": camera.up,
            "zoom": camera.zoom,
        })
        .to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetCamera")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((json,))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Sets the parallax that scripts read and change through `thisScene`.
    pub fn set_parallax(&mut self, parallax: &ScriptParallax) {
        let json = serde_json::json!({
            "cameraparallax": parallax.enabled,
            "cameraparallaxamount": parallax.amount,
            "cameraparallaxdelay": parallax.delay,
            "cameraparallaxmouseinfluence": parallax.mouse_influence,
        });
        self.call_global("__weSetSettings", (json.to_string(),));
    }

    /// Tells scripts the animations of the puppets and what plays them.
    pub fn set_puppets(&mut self, puppets: &[ScriptPuppet]) {
        let clip = |clip: &ScriptClip| {
            serde_json::json!({
                "id": clip.id,
                "name": clip.name,
                "fps": clip.fps,
                "length": clip.length,
                "mode": clip.mode,
            })
        };
        let animation = |animation: &ScriptAnimationLayer| {
            serde_json::json!({
                "source": animation.source,
                "clip": animation.clip,
                "name": animation.name,
                "rate": animation.rate,
                "blend": animation.blend,
                "visible": animation.visible,
                "additive": animation.additive,
            })
        };
        let puppets: Vec<_> = puppets
            .iter()
            .map(|puppet| {
                serde_json::json!({
                    "name": puppet.layer,
                    "bones": puppet.bones,
                    "clips": puppet.clips.iter().map(clip).collect::<Vec<_>>(),
                    "layers": puppet.animations.iter().map(animation).collect::<Vec<_>>(),
                })
            })
            .collect();
        let json = JsonValue::Array(puppets).to_string();
        self.call_global("__weSetPuppets", (json,));
    }

    /// Tells scripts where the bones of some puppets are.
    pub fn set_poses(&mut self, poses: &[ScriptPose<'_>]) {
        let poses: Vec<_> = poses
            .iter()
            .map(|pose| serde_json::json!([pose.layer, pose.place, pose.bones]))
            .collect();
        let json = JsonValue::Array(poses).to_string();
        self.call_global("__weSetPoses", (json,));
    }

    /// Sends a cursor event to the scripts of the layers that it is for.
    pub fn send_cursor_event(&mut self, event: CursorEvent, world: [f32; 3], hits: &[CursorHit]) {
        if hits.is_empty() {
            return;
        }
        let layers: Vec<_> = hits
            .iter()
            .map(|hit| serde_json::json!([hit.layer, hit.local[0], hit.local[1]]))
            .collect();
        let json = serde_json::json!({ "world": world, "layers": layers }).to_string();
        self.call_global("__weSendCursorEvent", (event.name(), json));
    }

    /// Tells scripts whether the main button of the mouse is pressed.
    pub fn set_cursor_button(&mut self, down: bool) {
        self.call_global("__weSetCursorButton", (down,));
    }

    /// Unique names of the layers with scripts that listen to the cursor.
    pub fn cursor_layers(&mut self) -> HashSet<String> {
        self.with_timeout(|ctx| {
            ctx.eval::<String, _>("globalThis.__weCursorLayers()")
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))
        })
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
    }

    /// What the scripts keep in `shared`.
    pub fn shared_values(&mut self) -> serde_json::Map<String, JsonValue> {
        self.with_timeout(|ctx| {
            ctx.eval::<String, _>("globalThis.__weSharedValues()")
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))
        })
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
    }

    /// Tells scripts the size of the layers, by their unique names.
    pub fn set_layer_sizes(&mut self, sizes: &[(&str, [f32; 2])]) {
        let sizes: Vec<_> = sizes
            .iter()
            .map(|(name, [width, height])| serde_json::json!([name, width, height]))
            .collect();
        let json = JsonValue::Array(sizes).to_string();
        self.call_global("__weSetLayerSizes", (json,));
    }

    /// Calls a function of the preamble that returns nothing.
    fn call_global<A>(&mut self, name: &str, args: A)
    where
        A: for<'js> rquickjs::function::IntoArgs<'js>,
    {
        let result = self.with_timeout(|ctx| {
            let function: Function = ctx
                .globals()
                .get(name)
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))?;
            function
                .call::<_, ()>(args)
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))
        });
        if let Err(err) = result {
            tracing::warn!("{name}: {err}");
        }
    }

    /// Drains any cross-layer property mutations written via `thisScene.getLayer(name)` during
    /// `init`, `cursorDown`, or `update` (zero allocations when no cross-layer writes occurred).
    pub fn take_layer_mutations(&mut self) -> HashMap<String, ScriptLayerChanges> {
        let json_opt = self
            .with_timeout(|ctx| {
                let take: Function = ctx
                    .globals()
                    .get("__weTakeLayerMutations")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                let res: JsValue = take
                    .call::<_, JsValue>(())
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                Ok(res.as_string().and_then(|s| s.to_string().ok()))
            })
            .ok()
            .flatten();

        let Some(raw) = json_opt else {
            return HashMap::new();
        };
        let Ok(arr) = serde_json::from_str::<Vec<JsonValue>>(&raw) else {
            return HashMap::new();
        };
        let mut out = HashMap::with_capacity(arr.len());
        for item in arr {
            let Some(name) = item.get("name").and_then(JsonValue::as_str) else {
                continue;
            };
            let number = |key: &str| Some(item.get(key)?.as_f64()? as f32);
            let string = |key: &str| Some(item.get(key)?.as_str()?.to_string());
            let list = |key: &str| item.get(key).and_then(JsonValue::as_array);
            let vec3 = |key: &str| {
                let v = item.get(key)?.as_array()?;
                let at = |i: usize| Some(v.get(i)?.as_f64()? as f32);
                Some([at(0)?, at(1)?, at(2)?])
            };
            out.insert(
                name.to_string(),
                ScriptLayerChanges {
                    origin: vec3("origin"),
                    scale: vec3("scale"),
                    angles: vec3("angles"),
                    alpha: number("alpha"),
                    visible: item.get("visible").and_then(JsonValue::as_bool),
                    color: vec3("color"),
                    text: string("text"),
                    tex_frame: number("texFrame").map(|n| n as usize),
                    alignment: string("alignment"),
                    solid: item.get("solid").and_then(JsonValue::as_bool),
                    effects: list("effects")
                        .map(|shown| shown.iter().filter_map(JsonValue::as_bool).collect()),
                    animations: list("animations")
                        .map(|a| a.iter().filter_map(ScriptAnimation::from_json).collect()),
                },
            );
        }
        out
    }

    /// Drains any dynamic layer ops (`createLayer`/`destroyLayer`/`sortLayer`) and sound
    /// `.play()` triggers queued during `init`, `cursorDown`, or `update` (zero allocations
    /// when no dynamic ops occurred).
    pub fn take_scene_ops(&mut self) -> SceneScriptOps {
        let json_opt = self
            .with_timeout(|ctx| {
                let take: Function = ctx
                    .globals()
                    .get("__weTakeSceneOps")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                let res: JsValue = take
                    .call::<_, JsValue>(())
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                Ok(res.as_string().and_then(|s| s.to_string().ok()))
            })
            .ok()
            .flatten();

        let Some(raw) = json_opt else {
            return SceneScriptOps::default();
        };
        let Ok(val) = serde_json::from_str::<JsonValue>(&raw) else {
            return SceneScriptOps::default();
        };
        let mut ops = SceneScriptOps::default();
        if let Some(arr) = val.get("layerOps").and_then(JsonValue::as_array) {
            for item in arr {
                let kind = item.get("op").and_then(JsonValue::as_str).unwrap_or("");
                let name = item
                    .get("name")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                match kind {
                    "create" => {
                        let asset = item
                            .get("asset")
                            .and_then(JsonValue::as_str)
                            .unwrap_or("")
                            .to_string();
                        ops.layer_ops.push(ScriptLayerOp::Create { name, asset });
                    }
                    "destroy" => ops.layer_ops.push(ScriptLayerOp::Destroy { name }),
                    "sort" => {
                        let index =
                            item.get("index").and_then(JsonValue::as_u64).unwrap_or(0) as usize;
                        ops.layer_ops.push(ScriptLayerOp::Sort { name, index });
                    }
                    _ => {}
                }
            }
        }
        if let Some(arr) = val.get("soundOps").and_then(JsonValue::as_array) {
            for item in arr {
                let Some(name) = item.get("name").and_then(JsonValue::as_str) else {
                    continue;
                };
                if name.is_empty() {
                    continue;
                }
                let name = name.to_string();
                match item.get("op").and_then(JsonValue::as_str) {
                    Some("play") => ops.sound_ops.push(ScriptSoundOp::Play(name)),
                    Some("stop") => ops.sound_ops.push(ScriptSoundOp::Stop(name)),
                    Some("pause") => ops.sound_ops.push(ScriptSoundOp::Pause(name)),
                    Some("volume") => {
                        let value = item.get("value").and_then(JsonValue::as_f64);
                        if let Some(value) = value {
                            ops.sound_ops
                                .push(ScriptSoundOp::Volume(name, value as f32));
                        }
                    }
                    _ => {}
                }
            }
        }
        ops.camera = val.get("camera").and_then(ScriptCamera::from_json);
        ops.parallax = val.get("settings").and_then(ScriptParallax::from_json);
        let read_puppets = val.get("readPuppets").and_then(JsonValue::as_array);
        ops.read_puppets = read_puppets.map(|names| {
            let names = names.iter().filter_map(JsonValue::as_str);
            names.map(str::to_string).collect()
        });
        ops
    }

    /// Tells the scripts what changed in the media that is playing: the track, its cover, the
    /// playback state or the position. The first call sends everything.
    pub fn dispatch_media(&mut self, snap: &MediaMetadataSnapshot) {
        if !self.uses_media {
            return;
        }
        let last = self.last_media.replace(snap.clone());
        let last = last.as_ref();
        let mut change = serde_json::json!({
            "timeline": { "position": snap.position_sec, "duration": snap.duration_sec },
        });
        if last.is_none() {
            change["status"] = serde_json::json!({ "enabled": true });
        }
        if last.is_none_or(|last| last.track_differs(snap)) {
            change["properties"] = serde_json::json!({
                "title": snap.title,
                "artist": snap.artist,
                "subTitle": snap.sub_title,
                "albumTitle": snap.album_title,
                "albumArtist": snap.album_artist,
                "genres": "",
                "contentType": "music",
            });
        }
        if last.is_none_or(|last| last.cover != snap.cover) {
            let colors = snap.cover.as_ref().map(|c| c.colors).unwrap_or_default();
            change["thumbnail"] = serde_json::json!({
                "hasThumbnail": snap.cover.is_some(),
                "primaryColor": colors.primary,
                "secondaryColor": colors.secondary,
                "tertiaryColor": colors.tertiary,
                "textColor": colors.text,
                "highContrastColor": colors.high_contrast,
            });
        }
        if last.is_none_or(|last| last.state != snap.state) {
            change["playback"] = serde_json::json!({ "state": snap.state.as_we_u32() });
        }
        let _ = self.with_timeout(|ctx| {
            ctx.eval::<(), _>(format!("globalThis.__weDispatchMedia({change});"))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Registers the timelines that `getAnimation()` can return, before the scripts that use them
    /// are compiled. Their numbers follow the order of `timelines`.
    pub fn add_timelines(&mut self, timelines: &[ScriptTimeline]) {
        for timeline in timelines {
            let event = |(frame, name)| serde_json::json!({ "frame": frame, "name": name });
            let json = serde_json::json!({
                "owner": timeline.owner,
                "layer": timeline.layer,
                "property": timeline.property,
                "name": timeline.name,
                "fps": timeline.fps,
                "length": timeline.length,
                "mode": timeline.mode,
                "startPaused": timeline.starts_paused,
                "leader": timeline.leader,
                "events": timeline.events.iter().cloned().map(event).collect::<Vec<_>>(),
            });
            let _ = self.with_timeout(|ctx| {
                ctx.eval::<(), _>(format!("globalThis.__weAddTimeline({json});"))
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
            });
        }
        self.timeline_count += timelines.len();
    }

    /// Current frame of every registered timeline.
    pub fn timeline_frames(&mut self) -> Vec<f32> {
        if self.timeline_count == 0 {
            return Vec::new();
        }
        self.with_timeout(|ctx| {
            let frames: Function = ctx
                .globals()
                .get("__weTimelineFrames")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            frames
                .call::<_, Vec<f32>>(())
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        })
        .unwrap_or_default()
    }

    /// Registers the effect `index` of a layer, whose visibility a script controls, for
    /// [`ScriptTarget::effect`].
    pub fn add_effect(&mut self, layer: &str, index: usize, visible: bool) -> ScriptedEffect {
        self.call_global("__weAddEffect", (layer, index, visible));
        self.effect_count += 1;
        ScriptedEffect(self.effect_count - 1)
    }

    /// Runs the script of an effect's visibility and returns whether the effect is shown.
    pub fn update_effect(&mut self, handle: ScriptHandle, effect: ScriptedEffect) -> bool {
        self.with_timeout(|ctx| {
            let step: Function = ctx
                .globals()
                .get("__weStepEffect")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            step.call::<_, bool>((handle.0, effect.0))
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))
        })
        .unwrap_or(true)
    }

    /// Compiles one SceneScript property into an isolated scope, injects resolved
    /// `scriptproperties` overrides, executes `init(initial_value)` if exported, and returns
    /// `(handle, value_after_init)`. If scripts are held, `init` does not run yet.
    pub fn compile_property(
        &mut self,
        label: &str,
        source: &str,
        script_properties: Option<&JsonValue>,
        user_props: &BTreeMap<String, JsonValue>,
        initial_value: &ScriptValue,
        layer_info: &ScriptLayerInfo,
    ) -> Result<(ScriptHandle, ScriptValue), ScriptError> {
        self.compile_property_of(
            ScriptTarget::default(),
            label,
            source,
            script_properties,
            user_props,
            initial_value,
            layer_info,
        )
    }

    /// Like [`Self::compile_property`], for a script that may use the timeline of its property or
    /// belongs to an effect instead of the layer itself.
    #[allow(clippy::too_many_arguments)]
    pub fn compile_property_of(
        &mut self,
        target: ScriptTarget<'_>,
        label: &str,
        source: &str,
        script_properties: Option<&JsonValue>,
        user_props: &BTreeMap<String, JsonValue>,
        initial_value: &ScriptValue,
        layer_info: &ScriptLayerInfo,
    ) -> Result<(ScriptHandle, ScriptValue), ScriptError> {
        let factory_js = wrap_scenescript_factory(source);
        let overrides_json = resolve_script_properties_json(script_properties, user_props);
        let layer_json = layer_info_to_json(layer_info, None);
        let id = self.scripts.len();

        // Most scripts only need their layer.
        let needs_object = target.effect.is_some()
            || (!target.owner.is_empty()
                && (source.contains("thisObject")
                    || source.contains("getAnimation")
                    || is_obfuscated(source)));

        let has_update = self.with_timeout(|ctx| {
            let factory: Function = ctx.eval(factory_js).map_err(|e| ScriptError::Compile {
                label: label.to_string(),
                message: format_js_error(&ctx, e),
            })?;

            let overrides_val: JsValue =
                ctx.eval(format!("({overrides_json})"))
                    .map_err(|e| ScriptError::Compile {
                        label: label.to_string(),
                        message: format!("overrides parse: {}", format_js_error(&ctx, e)),
                    })?;

            let this_layer: JsValue = ctx
                .eval(format!("globalThis.__weRegisterLayer({layer_json})"))
                .map_err(|e| ScriptError::Compile {
                    label: label.to_string(),
                    message: format!("thisLayer init: {}", format_js_error(&ctx, e)),
                })?;

            let this_scene: JsValue =
                ctx.globals()
                    .get("__weScene")
                    .map_err(|e| ScriptError::Compile {
                        label: label.to_string(),
                        message: format_js_error(&ctx, e),
                    })?;

            let this_object = if needs_object {
                ctx.globals()
                    .get::<_, Function>("__weBindObject")
                    .and_then(|bind| {
                        bind.call((
                            this_layer.clone(),
                            target.owner,
                            target.property,
                            target.effect.map(|e| e.0),
                        ))
                    })
                    .map_err(|e| ScriptError::Compile {
                        label: label.to_string(),
                        message: format!("thisObject: {}", format_js_error(&ctx, e)),
                    })?
            } else {
                this_layer.clone()
            };
            // On a script of the layer itself, both names mean the same.
            let this_layer = if target.effect.is_none() && target.owner == layer_info.name {
                this_object.clone()
            } else {
                this_layer
            };

            let record: JsValue = factory
                .call((this_layer, this_scene, this_object, overrides_val))
                .map_err(|e| ScriptError::Compile {
                    label: label.to_string(),
                    message: format!("instantiate: {}", format_js_error(&ctx, e)),
                })?;

            if target.effect.is_none()
                && target.owner == layer_info.name
                && let Some(record) = record.as_object()
            {
                record
                    .set("__layer", target.owner)
                    .and_then(|()| record.set("__property", target.property))
                    .map_err(|e| ScriptError::Compile {
                        label: label.to_string(),
                        message: format_js_error(&ctx, e),
                    })?;
            }
            let has_update = record.as_object().is_some_and(|record| {
                record
                    .get::<_, JsValue>("update")
                    .is_ok_and(|update| update.is_function())
            });
            let scripts_arr: Object =
                ctx.globals()
                    .get("__weScripts")
                    .map_err(|e| ScriptError::Compile {
                        label: label.to_string(),
                        message: format_js_error(&ctx, e),
                    })?;
            scripts_arr
                .set(id as u32, record)
                .map_err(|e| ScriptError::Compile {
                    label: label.to_string(),
                    message: format_js_error(&ctx, e),
                })?;

            Ok(has_update)
        })?;

        self.scripts.push(CompiledScriptMeta {
            label: label.to_string(),
            faulted: false,
            has_update,
            waiting: Some(initial_value.clone()),
            started: None,
        });
        let mut value = initial_value.clone();
        if !self.holds_scripts {
            if let Err(err) = self.start_script(id) {
                self.scripts.pop();
                return Err(ScriptError::Compile {
                    label: label.to_string(),
                    message: format!("init(): {err}"),
                });
            }
            if let Some(started) = self.scripts[id].started.take() {
                value = started;
            }
        }
        self.refresh_listeners();
        Ok((ScriptHandle(id), value))
    }

    /// Makes the scripts that are compiled from now on wait for [`Self::start_scripts`]: Wallpaper
    /// Engine runs `init()` when all the layers are loaded.
    pub fn hold_scripts(&mut self) {
        self.holds_scripts = true;
        self.loading = true;
    }

    /// Runs `init()` of the scripts that are waiting, in the order in which they were compiled. Their
    /// properties take what it returns in their first update.
    pub fn start_scripts(&mut self) {
        self.holds_scripts = false;
        for id in 0..self.scripts.len() {
            if let Err(err) = self.start_script(id) {
                let label = &self.scripts[id].label;
                tracing::warn!("Disabling SceneScript `{label}`: init(): {err}");
            }
        }
        self.loading = false;
        self.refresh_listeners();
    }

    /// Value that `init()` gave to the property of a script, if nothing took it yet.
    pub fn take_started(&mut self, handle: ScriptHandle) -> Option<ScriptValue> {
        self.scripts.get_mut(handle.0)?.started.take()
    }

    fn start_script(&mut self, id: usize) -> Result<(), ScriptError> {
        let waiting = self.scripts.get_mut(id).and_then(|s| s.waiting.take());
        let Some(initial) = waiting else {
            return Ok(());
        };
        // While a scene loads, Wallpaper Engine's `engine.timeOfDay` still reads 0 in `init()`.
        // Wallpapers lean on that: one that picks its day or night picture there gets it right
        // only because the first `update()` then sees the time change.
        let loading = self.loading;
        let started = self.with_timeout(|ctx| {
            ctx.globals()
                .set("__weLoading", loading)
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))?;
            let eval_init: Function = ctx
                .globals()
                .get("__weEvalInit")
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))?;
            let value: Result<JsValue, ScriptError> = eval_init
                .call((id as u32, script_value_to_js(&ctx, &initial)?))
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)));
            ctx.globals()
                .set("__weLoading", false)
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))?;
            let value = value?;
            Ok((!value.is_undefined()).then(|| js_to_script_value(&value, &initial)))
        });
        let script = &mut self.scripts[id];
        script.faulted = started.is_err();
        script.started = started?;
        Ok(())
    }

    /// Finds out what the scripts listen to, which decides what the scene has to follow.
    fn refresh_listeners(&mut self) {
        if !self.uses_audio
            && let Ok(has_audio) = self.with_timeout(|ctx| {
                let f: Function = ctx
                    .globals()
                    .get("__weHasAudioBuffers")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                f.call::<_, bool>(())
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
            })
        {
            self.uses_audio = has_audio;
        }
        if !self.uses_media
            && let Ok(has_media) = self.with_timeout(|ctx| {
                let f: Function = ctx
                    .globals()
                    .get("__weHasMediaListeners")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                f.call::<_, bool>(())
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
            })
        {
            self.uses_media = has_media;
        }
        if !self.has_cursor_handlers
            && let Ok(has_cursor) = self.with_timeout(|ctx| {
                let f: Function = ctx
                    .globals()
                    .get("__weHasCursorHandlers")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                f.call::<_, bool>(())
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
            })
        {
            self.has_cursor_handlers = has_cursor;
        }
    }

    /// Configures spritesheet frame count and loop duration for a registered layer so
    /// `thisLayer.getTextureAnimation()` exposes accurate `frameCount`, `duration`, `play()`,
    /// `pause()`, `stop()`, and `getFrame()`.
    pub fn set_layer_texture_animation(&mut self, name: &str, frame_count: usize, duration: f32) {
        let name = name.to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetLayerTexAnim")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((name, frame_count as i32, f64::from(duration)))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Sets what `isPlaying()` and `volume` answer for a sound layer before any script runs.
    pub fn set_sound_state(&mut self, name: &str, playing: bool, volume: f32) {
        let name = name.to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetSoundState")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((name, playing, f64::from(volume.clamp(0.0, 1.0))))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Tells scripts that a sound layer started or ended without one of their calls.
    pub fn set_sound_playing(&mut self, name: &str, playing: bool) {
        let name = name.to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetSoundPlaying")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((name, playing))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Sets a sound layer's volume as if a script had, so that the player hears of it.
    pub fn set_sound_volume(&mut self, name: &str, volume: f32) {
        let name = name.to_string();
        let _ = self.with_timeout(|ctx| {
            let f: Function = ctx
                .globals()
                .get("__weSetSoundVolume")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            f.call::<_, ()>((name, f64::from(volume)))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        });
    }

    /// Advances global `engine.frametime`, `engine.runtime`, scheduled timers (`setTimeout`/`setInterval`),
    /// cursor position, and registered audio buffers once per rendered frame.
    pub fn begin_frame(
        &mut self,
        frametime: f32,
        runtime: f32,
        audio: &AudioSpectrumSnapshot,
        cursor_world: [f32; 3],
    ) {
        let uses_audio = self.uses_audio;
        let is_silent = uses_audio && audio.is_silent();
        let push_audio = uses_audio && (!is_silent || !self.sent_silent_audio);
        if uses_audio {
            self.sent_silent_audio = is_silent;
        }
        let _ = self.with_timeout(|ctx| {
            let tick_fn: Function = ctx
                .globals()
                .get("__weTickFrame")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            tick_fn
                .call::<_, ()>((
                    f64::from(frametime),
                    f64::from(runtime),
                    f64::from(cursor_world[0]),
                    f64::from(cursor_world[1]),
                    f64::from(cursor_world[2]),
                ))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;

            if push_audio {
                let update_audio: Function = ctx
                    .globals()
                    .get("__weUpdateAudioBuffers")
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
                let left_vec: Vec<f32> = audio.left_64.to_vec();
                let right_vec: Vec<f32> = audio.right_64.to_vec();
                update_audio
                    .call::<_, ()>((left_vec, right_vec))
                    .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            }
            Ok(())
        });
    }

    /// Runs `update(current)` for a float property, falling back to `current` if the script faults.
    pub fn update_f32(&mut self, handle: ScriptHandle, current: f32) -> f32 {
        match self.eval_update(handle, &ScriptValue::Float(current)) {
            ScriptValue::Float(v) if v.is_finite() => v,
            _ => current,
        }
    }

    /// Runs `update(current)` for a boolean property, falling back to `current` if the script faults.
    pub fn update_bool(&mut self, handle: ScriptHandle, current: bool) -> bool {
        match self.eval_update(handle, &ScriptValue::Bool(current)) {
            ScriptValue::Bool(v) => v,
            _ => current,
        }
    }

    /// Runs `update(current)` for a string property (e.g. `Text` layers), falling back to `current` on fault.
    pub fn update_string(&mut self, handle: ScriptHandle, current: &str) -> String {
        match self.eval_update(handle, &ScriptValue::String(current.to_string())) {
            ScriptValue::String(s) => s,
            _ => current.to_string(),
        }
    }

    /// Runs `update(current)` for a 3D vector / RGB color property, falling back to `current` on fault.
    pub fn update_vec3(&mut self, handle: ScriptHandle, current: [f32; 3]) -> [f32; 3] {
        match self.eval_update(handle, &ScriptValue::Vec3(current)) {
            ScriptValue::Vec3(v) if v.iter().all(|c| c.is_finite()) => v,
            _ => current,
        }
    }

    /// Runs `update(current)` for a property of any type, keeping the type of `current`.
    pub fn update_value(&mut self, handle: ScriptHandle, current: &ScriptValue) -> ScriptValue {
        self.eval_update(handle, current)
    }

    fn eval_update(&mut self, handle: ScriptHandle, fallback: &ScriptValue) -> ScriptValue {
        if let Err(err) = self.start_script(handle.0) {
            tracing::warn!("Disabling SceneScript: init(): {err}");
        }
        let Some(meta) = self.scripts.get_mut(handle.0) else {
            return fallback.clone();
        };
        let started = meta.started.take();
        let fallback = started.as_ref().unwrap_or(fallback);
        if meta.faulted || !meta.has_update {
            return fallback.clone();
        }
        let result = self.with_timeout(|ctx| {
            let eval_fn: Function = ctx.globals().get("__weEvalUpdate").map_err(|_| {
                ScriptError::RuntimeInit(format_js_error(&ctx, rquickjs::Error::Exception))
            })?;
            let arg = script_value_to_js(&ctx, fallback)?;
            let out: JsValue = eval_fn
                .call((handle.0 as u32, arg))
                .map_err(|e| ScriptError::RuntimeInit(format_js_error(&ctx, e)))?;
            Ok(js_to_script_value(&out, fallback))
        });

        match result {
            Ok(v) => v,
            Err(err) => {
                if let Some(m) = self.scripts.get_mut(handle.0) {
                    tracing::warn!("Disabling faulted SceneScript `{}`: {err}", m.label);
                    m.faulted = true;
                }
                fallback.clone()
            }
        }
    }

    fn with_timeout<T, F>(&self, f: F) -> Result<T, ScriptError>
    where
        F: FnOnce(rquickjs::Ctx<'_>) -> Result<T, ScriptError>,
    {
        let now_ns = self.epoch.elapsed().as_nanos() as u64;
        let limit =
            now_ns.saturating_add(Duration::from_millis(SCRIPT_CALL_TIMEOUT_MS).as_nanos() as u64);
        self.deadline_ns.store(limit, Ordering::Relaxed);
        let res = self.context.with(f);
        self.deadline_ns.store(0, Ordering::Relaxed);
        res
    }
}

fn script_value_to_js<'js>(
    ctx: &rquickjs::Ctx<'js>,
    val: &ScriptValue,
) -> Result<JsValue<'js>, ScriptError> {
    match val {
        ScriptValue::Float(v) => Ok(JsValue::new_float(ctx.clone(), f64::from(*v))),
        ScriptValue::Bool(b) => Ok(JsValue::new_bool(ctx.clone(), *b)),
        ScriptValue::String(s) => rquickjs::String::from_str(ctx.clone(), s)
            .map(rquickjs::String::into_value)
            .map_err(|e| ScriptError::RuntimeInit(e.to_string())),
        ScriptValue::Vec2(v) => {
            let make: Function = ctx
                .globals()
                .get("__weMakeVec2")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            make.call((f64::from(v[0]), f64::from(v[1])))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        }
        ScriptValue::Vec3(v) => {
            let make: Function = ctx
                .globals()
                .get("__weMakeVec3")
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))?;
            make.call((f64::from(v[0]), f64::from(v[1]), f64::from(v[2])))
                .map_err(|e| ScriptError::RuntimeInit(e.to_string()))
        }
    }
}

fn js_to_script_value(val: &JsValue<'_>, template: &ScriptValue) -> ScriptValue {
    if val.is_undefined() || val.is_null() {
        return template.clone();
    }
    match template {
        ScriptValue::Float(def) => {
            let n = val
                .as_number()
                .map(|v| v as f32)
                .or_else(|| val.as_bool().map(|b| if b { 1.0 } else { 0.0 }))
                .unwrap_or(*def);
            ScriptValue::Float(if n.is_finite() { n } else { *def })
        }
        ScriptValue::Bool(def) => {
            let b = val
                .as_bool()
                .or_else(|| val.as_number().map(|n| n != 0.0))
                .unwrap_or(*def);
            ScriptValue::Bool(b)
        }
        ScriptValue::String(def) => {
            if let Some(s) = val.as_string().and_then(|js| js.to_string().ok()) {
                ScriptValue::String(s)
            } else if let Some(n) = val.as_number() {
                ScriptValue::String(format!("{n}"))
            } else if let Some(b) = val.as_bool() {
                ScriptValue::String(b.to_string())
            } else {
                ScriptValue::String(def.clone())
            }
        }
        ScriptValue::Vec2(def) => {
            if let Some(obj) = val.as_object() {
                let x = obj.get::<_, f64>("x").map(|v| v as f32).unwrap_or(def[0]);
                let y = obj.get::<_, f64>("y").map(|v| v as f32).unwrap_or(def[1]);
                ScriptValue::Vec2([x, y])
            } else {
                ScriptValue::Vec2(*def)
            }
        }
        ScriptValue::Vec3(def) => {
            if let Some(obj) = val.as_object() {
                let x = obj.get::<_, f64>("x").map(|v| v as f32).unwrap_or(def[0]);
                let y = obj.get::<_, f64>("y").map(|v| v as f32).unwrap_or(def[1]);
                let z = obj.get::<_, f64>("z").map(|v| v as f32).unwrap_or(def[2]);
                ScriptValue::Vec3([x, y, z])
            } else if let Some(n) = val.as_number() {
                let f = n as f32;
                ScriptValue::Vec3([f, f, f])
            } else {
                ScriptValue::Vec3(*def)
            }
        }
    }
}

fn format_js_error(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if matches!(err, rquickjs::Error::Exception) {
        let exc = ctx.catch();
        if let Some(obj) = exc.as_object()
            && let Ok(msg) = obj.get::<_, String>("message")
        {
            return msg;
        }
        if let Some(s) = exc.as_string().and_then(|s| s.to_string().ok()) {
            return s;
        }
    }
    err.to_string()
}

/// Resolves `scriptproperties` from `scene.json`, including nested `{ "user": "...", "value": ... }`
/// user-property bindings, into a clean JSON object literal string.
fn resolve_script_properties_json(
    script_props: Option<&JsonValue>,
    user_props: &BTreeMap<String, JsonValue>,
) -> String {
    let Some(JsonValue::Object(map)) = script_props else {
        return "{}".to_string();
    };
    let mut resolved = serde_json::Map::with_capacity(map.len());
    for (key, val) in map {
        let eff = if let Some(obj) = val.as_object() {
            if let Some(user_val) = obj.get("user") {
                if let Some(user_key) = user_val.as_str() {
                    user_props
                        .get(user_key)
                        .cloned()
                        .or_else(|| obj.get("value").cloned())
                        .unwrap_or(JsonValue::Null)
                } else if let Some(cond_obj) = user_val.as_object() {
                    let name = cond_obj
                        .get("name")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let expected = cond_obj.get("condition");
                    match (user_props.get(name), expected) {
                        (Some(actual), Some(exp)) => {
                            JsonValue::Bool(json_loosely_equal(actual, exp))
                        }
                        (Some(actual), None) => actual.clone(),
                        _ => obj.get("value").cloned().unwrap_or(JsonValue::Null),
                    }
                } else {
                    obj.get("value").cloned().unwrap_or_else(|| val.clone())
                }
            } else if let Some(inner) = obj.get("value") {
                inner.clone()
            } else {
                val.clone()
            }
        } else {
            val.clone()
        };
        resolved.insert(key.clone(), eff);
    }
    serde_json::to_string(&JsonValue::Object(resolved)).unwrap_or_else(|_| "{}".to_string())
}

fn json_loosely_equal(a: &JsonValue, b: &JsonValue) -> bool {
    if a == b {
        return true;
    }
    let sa = match a {
        JsonValue::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };
    let sb = match b {
        JsonValue::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };
    sa.eq_ignore_ascii_case(&sb)
}

fn layer_info_to_json(info: &ScriptLayerInfo, parent: Option<&str>) -> String {
    let effects = info.effects.as_ref().map(|effects| {
        effects
            .iter()
            .map(|(name, visible)| serde_json::json!({ "name": name, "visible": visible }))
            .collect::<Vec<_>>()
    });
    serde_json::json!({
        "name": info.name,
        "origin": info.origin,
        "scale": info.scale,
        "angles": info.angles,
        "alpha": info.alpha,
        "visible": info.visible,
        "color": info.color,
        "text": info.text,
        "alignment": info.alignment,
        "solid": info.solid,
        "effects": effects,
        "parent": parent,
    })
    .to_string()
}

/// Returns the crate identifier for smoke testing the workspace layout.
#[must_use]
pub const fn crate_name() -> &'static str {
    "frame-script"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_script_can_swap_music_layers() {
        let script = r#"
'use strict';
let day = 'day', night = 'night';
export function init(value) {
    day = thisScene.getLayer(day);
    night = thisScene.getLayer(night);
    day.stop();
    night.stop();
    return value;
}
export function update(value) {
    if (night.isPlaying()) night.stop();
    if (!day.isPlaying()) day.play();
    day.volume = 0.25;
    return value;
}
"#;
        let user_props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &user_props).expect("engine init");
        for name in ["day", "night"] {
            engine.register_layer_snapshot(
                &ScriptLayerInfo {
                    name: name.into(),
                    ..ScriptLayerInfo::default()
                },
                None,
            );
            engine.set_sound_state(name, false, 0.5);
        }
        let (handle, _) = engine
            .compile_property(
                "day.volume",
                script,
                None,
                &user_props,
                &ScriptValue::Float(0.5),
                &ScriptLayerInfo {
                    name: "day".into(),
                    ..ScriptLayerInfo::default()
                },
            )
            .expect("compile volume script");
        let stop = |name: &str| ScriptSoundOp::Stop(name.into());
        assert_eq!(
            engine.take_scene_ops().sound_ops,
            [stop("day"), stop("night")]
        );

        engine.begin_frame(1.0 / 60.0, 0.016, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
        assert_eq!(engine.update_f32(handle, 0.5), 0.5);
        assert_eq!(
            engine.take_scene_ops().sound_ops,
            [
                ScriptSoundOp::Play("day".into()),
                ScriptSoundOp::Volume("day".into(), 0.25)
            ]
        );
        // Playing already and at that volume: nothing more to ask for.
        engine.begin_frame(1.0 / 60.0, 0.032, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
        engine.update_f32(handle, 0.5);
        assert!(engine.take_scene_ops().sound_ops.is_empty());
        // The player saying the track ended brings the next `play()`.
        engine.set_sound_playing("day", false);
        engine.begin_frame(1.0 / 60.0, 0.048, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
        engine.update_f32(handle, 0.5);
        assert_eq!(
            engine.take_scene_ops().sound_ops,
            [ScriptSoundOp::Play("day".into())]
        );
    }

    #[test]
    fn clock_scenescript_formats_local_time_and_respects_user_property_override() {
        let script = r#"
'use strict';

export var scriptProperties = createScriptProperties()
    .addCheckbox({ name: 'use24hFormat', label: '24h', value: true })
    .addCheckbox({ name: 'showSeconds', label: 'sec', value: false })
    .addText({ name: 'delimiter', label: 'delim', value: ':' })
    .finish();

export function update(value) {
    let time = new Date();
    var hours = time.getHours();
    if (!scriptProperties.use24hFormat) {
        hours %= 12;
        if (hours == 0) hours = 12;
    }
    hours = ("00" + hours).slice(-2);
    let minutes = ("00" + time.getMinutes()).slice(-2);
    value = hours + scriptProperties.delimiter + minutes;
    if (scriptProperties.showSeconds) {
        let seconds = ("00" + time.getSeconds()).slice(-2);
        value += scriptProperties.delimiter + seconds;
    }
    return value;
}
"#;

        let mut user_props = BTreeMap::new();
        user_props.insert("_24hrsformat".to_string(), JsonValue::Bool(true));

        let script_props = serde_json::json!({
            "delimiter": ":",
            "showSeconds": true,
            "use24hFormat": { "user": "_24hrsformat", "value": true }
        });

        let mut engine = SceneScriptEngine::new((1920, 1080), &user_props).expect("engine init");
        let (handle, _) = engine
            .compile_property(
                "Clock.text",
                script,
                Some(&script_props),
                &user_props,
                &ScriptValue::String("12:34".into()),
                &ScriptLayerInfo::default(),
            )
            .expect("compile clock script");

        assert!(!engine.uses_audio());
        engine.begin_frame(1.0 / 60.0, 0.016, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
        let formatted = engine.update_string(handle, "12:34");
        // Expect `HH:MM:SS` (8 ASCII chars with two colons).
        assert_eq!(formatted.len(), 8, "unexpected clock format: {formatted}");
        assert_eq!(&formatted[2..3], ":");
        assert_eq!(&formatted[5..6], ":");
        assert!(formatted[0..2].parse::<u32>().unwrap() < 24);
        assert!(formatted[3..5].parse::<u32>().unwrap() < 60);
        assert!(formatted[6..8].parse::<u32>().unwrap() < 60);
    }

    #[test]
    fn flicker_scenescript_and_isolated_scopes_run_cleanly() {
        let flicker_script = r#"
'use strict';
export var scriptProperties = createScriptProperties()
    .addSlider({ name: 'speed', value: 1, min: 0, max: 2 })
    .addSlider({ name: 'min', value: 0, min: 0, max: 1 })
    .addSlider({ name: 'max', value: 1, min: 0, max: 1 })
    .addSlider({ name: 'smooth', value: 0.5, min: 0, max: 1 })
    .finish();

var initialValue;
var flickerBase = 0;
var flickerUpdateTimer = 0.0;
var lastFlickerValue = 0.0;
var nextFlickerValue = 0.0;
const referenceDelay = 0.1;

export function update() {
    flickerUpdateTimer -= engine.frametime * scriptProperties.speed;
    if (flickerUpdateTimer <= 0.0) {
        ++flickerBase;
        lastFlickerValue = nextFlickerValue;
        var dotProduct = flickerBase * 12.9898 + flickerBase * 78.233;
        nextFlickerValue = (Math.sin(dotProduct) * 43758.5453123) % 1.0;
        flickerUpdateTimer = referenceDelay;
    }
    var flickerTime = Math.pow(flickerUpdateTimer / referenceDelay, scriptProperties.smooth);
    var flickerValue = (nextFlickerValue + (lastFlickerValue - nextFlickerValue) * flickerTime);
    return initialValue + (scriptProperties.min + flickerValue * (scriptProperties.max - scriptProperties.min));
}

export function init(value) {
    initialValue = value;
}
"#;
        // Second script also defines `export var scriptProperties` — must NOT overwrite first!
        let other_script = r#"
'use strict';
export var scriptProperties = createScriptProperties()
    .addText({ name: 'speed', value: 'NOT_A_NUMBER' })
    .finish();
export function update(v) { return scriptProperties.speed; }
"#;

        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let sp = serde_json::json!({ "speed": 0.5, "min": 0.0, "max": 0.5, "smooth": 1.0 });

        let (h_flicker, _) = engine
            .compile_property(
                "Head sway.blend",
                flicker_script,
                Some(&sp),
                &props,
                &ScriptValue::Float(1.0),
                &ScriptLayerInfo::default(),
            )
            .expect("compile flicker");
        let (h_other, _) = engine
            .compile_property(
                "Other.text",
                other_script,
                None,
                &props,
                &ScriptValue::String(String::new()),
                &ScriptLayerInfo::default(),
            )
            .expect("compile other");

        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for i in 0..120 {
            engine.begin_frame(
                1.0 / 60.0,
                i as f32 / 60.0,
                &AudioSpectrumSnapshot::SILENT,
                [0.0; 3],
            );
            let v = engine.update_f32(h_flicker, 1.0);
            assert!(v.is_finite(), "frame {i}: got non-finite {v}");
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
        assert!(
            max_v > min_v + 0.01,
            "flicker should vary over time: min={min_v}, max={max_v}"
        );
        assert_eq!(engine.update_string(h_other, ""), "NOT_A_NUMBER");
    }

    #[test]
    fn audio_wemath_and_settimeout_script_reacts_to_live_audio() {
        let script = r#"
'use strict';
import * as WEMath from 'WEMath';

export var scriptProperties = createScriptProperties()
    .addCheckbox({ name: 'media', value: false })
    .addCheckbox({ name: 'invert', value: false })
    .addSlider({ name: 'min', value: 0 })
    .addSlider({ name: 'max', value: 1 })
    .addSlider({ name: 'timerIn', value: 0.05 })
    .addSlider({ name: 'timerOut', value: 0.05 })
    .addSlider({ name: 'fadeInDur', value: 0.1 })
    .addSlider({ name: 'fadeOutDur', value: 0.1 })
    .finish();

const vecToggles = new Vec3(1, 1, 1);
const audioBuffer = engine.registerAudioBuffers(16);
let state, oldState, target, dur = 0, isVector, stopTimeout;

export function update(value) {
    if (oldState == undefined) {
        oldState = state;
        target = state ? scriptProperties.max : scriptProperties.min;
        return target = isVector ? lerp(value, new Vec3(target), vecToggles) : target;
    }
    if (!scriptProperties.media) state = !!(audioBuffer.average.reduce((a, b) => a + b)) ^ scriptProperties.invert;
    if (oldState != state) {
        oldState = state;
        if (stopTimeout) stopTimeout();
        if (state) stopTimeout = engine.setTimeout(() => { setTarget(scriptProperties.max, scriptProperties.fadeInDur); }, scriptProperties.timerIn * 1000);
        else stopTimeout = engine.setTimeout(() => { setTarget(scriptProperties.min, scriptProperties.fadeOutDur); }, scriptProperties.timerOut * 1000);
    }
    return lerp(value, target, dur);
}
function setTarget(targ, fadeDur) {
    target = isVector ? new Vec3(targ) : targ;
    dur = engine.frametime / Math.max(0.0001, fadeDur);
    dur = isVector ? vecToggles.multiply(dur) : dur;
}
function lerp(a, b, value) {
    return Math.max(scriptProperties.min, Math.min(WEMath.mix(a, b, value), scriptProperties.max));
}
export function init(value) {
    isVector = value.hasOwnProperty("x");
    dur = isVector ? new Vec3(dur) : dur;
    if (!scriptProperties.media) {
        state = !!(audioBuffer.average.reduce((a, b) => a + b)) ^ scriptProperties.invert;
        target = state ? scriptProperties.max : scriptProperties.min;
        return target;
    }
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let (handle, init_val) = engine
            .compile_property(
                "AudioFade.alpha",
                script,
                None,
                &props,
                &ScriptValue::Float(1.0),
                &ScriptLayerInfo::default(),
            )
            .expect("compile audio script");

        assert!(engine.uses_audio());
        let mut cur = match init_val {
            ScriptValue::Float(v) => v,
            _ => panic!("expected float"),
        };
        assert!(cur < 0.01, "silent init should be 0.0, got {cur}");

        // Feed live loud audio for 0.5 seconds so timerIn (50 ms) fires and fades alpha up.
        let loud = AudioSpectrumSnapshot {
            left_64: [0.6; 64],
            right_64: [0.6; 64],
            peak: 0.6,
        };
        for i in 1..=30 {
            engine.begin_frame(1.0 / 60.0, i as f32 / 60.0, &loud, [0.0; 3]);
            cur = engine.update_f32(handle, cur);
        }
        assert!(
            cur > 0.5,
            "alpha should fade toward 1.0 under live audio, got {cur}"
        );
    }

    #[test]
    fn runaway_infinite_loop_is_aborted_cleanly_by_interrupt_guard() {
        let evil = r#"
export function update(value) {
    while (true) {}
    return 999.0;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let (handle, _) = engine
            .compile_property(
                "Evil.alpha",
                evil,
                None,
                &props,
                &ScriptValue::Float(0.75),
                &ScriptLayerInfo::default(),
            )
            .expect("compile evil");

        let t0 = Instant::now();
        let v1 = engine.update_f32(handle, 0.75);
        let elapsed = t0.elapsed();
        assert!((v1 - 0.75).abs() < 1e-6);
        assert!(
            elapsed < Duration::from_millis(500),
            "interrupt guard took too long: {elapsed:?}"
        );

        // Subsequent calls skip the faulted script in microseconds!
        let t1 = Instant::now();
        let v2 = engine.update_f32(handle, 0.75);
        assert!((v2 - 0.75).abs() < 1e-6);
        assert!(t1.elapsed() < Duration::from_millis(5));
    }

    #[test]
    fn media_listeners_and_get_layer_cross_references_work_live() {
        use frame_audio::MediaPlaybackState;

        let artist_script = r#"
'use strict';
export let __workshopId = '2877039332';
var mediaData = "";
export function update(value) { return mediaData; }
export function mediaPropertiesChanged(event) { mediaData = event.artist; }
"#;
        let sibling_script = r#"
'use strict';
export function update(v) {
    const other = thisScene.getLayer('Artist Name');
    return other ? other.alpha : -1;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let artist_info = ScriptLayerInfo {
            name: "Artist Name".into(),
            alpha: 0.42,
            ..Default::default()
        };
        let (h_artist, _) = engine
            .compile_property(
                "Artist Name.text",
                artist_script,
                None,
                &props,
                &ScriptValue::String("Artist Name".into()),
                &artist_info,
            )
            .expect("compile artist");
        let (h_sib, _) = engine
            .compile_property(
                "Sibling.alpha",
                sibling_script,
                None,
                &props,
                &ScriptValue::Float(1.0),
                &ScriptLayerInfo {
                    name: "Sibling".into(),
                    ..Default::default()
                },
            )
            .expect("compile sibling");

        assert!(engine.uses_media());
        assert_eq!(engine.update_string(h_artist, "Artist Name"), "");

        engine.dispatch_media(&MediaMetadataSnapshot {
            title: "Suburbs".into(),
            artist: "ChillLofi".into(),
            state: MediaPlaybackState::Playing,
            position_sec: 12.5,
            duration_sec: 180.0,
            ..Default::default()
        });
        assert_eq!(engine.update_string(h_artist, ""), "ChillLofi");
        assert!((engine.update_f32(h_sib, 1.0) - 0.42).abs() < 1e-4);
    }

    #[test]
    fn media_timeline_and_status_listeners_receive_dispatched_events() {
        use frame_audio::MediaPlaybackState;

        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("init engine");
        let script = r#"
'use strict';
let lastSummary = 'waiting';
export function mediaStatusChanged(ev) {
    if (ev && ev.enabled) lastSummary = 'enabled';
}
export function mediaTimelineChanged(ev) {
    lastSummary = Math.round(ev.position) + '/' + Math.round(ev.duration);
}
export function update() {
    return lastSummary;
}
"#;
        let (h, _) = engine
            .compile_property(
                "lyrics_pos",
                script,
                None,
                &props,
                &ScriptValue::String("waiting".into()),
                &ScriptLayerInfo {
                    name: "Lyrics".into(),
                    ..Default::default()
                },
            )
            .expect("compile timeline listener");
        assert!(engine.uses_media());
        engine.dispatch_media(&MediaMetadataSnapshot {
            title: "Song".into(),
            artist: "Band".into(),
            state: MediaPlaybackState::Playing,
            position_sec: 42.0,
            duration_sec: 210.0,
            ..Default::default()
        });
        assert_eq!(engine.update_string(h, ""), "42/210");
    }

    #[test]
    fn a_layer_finds_its_own_place_among_layers_of_the_same_name() {
        let mut engine = SceneScriptEngine::new((100, 100), &BTreeMap::new()).expect("engine");
        let second = format!("Spiral{LAYER_KEY_SEPARATOR}2");
        engine.set_layer_order(["Spiral", "Bars", second.as_str()].into_iter());
        let info = ScriptLayerInfo {
            name: second.clone(),
            ..Default::default()
        };
        let source = "
            export function init() {
                thisLayer.text = thisScene.getLayerIndex(thisLayer) + ' '
                    + thisScene.getLayerIndex('Spiral');
            }
            export function update(value) { return value; }";
        engine
            .compile_property(
                "Spiral.visible",
                source,
                None,
                &BTreeMap::new(),
                &ScriptValue::Bool(true),
                &info,
            )
            .expect("script compiles");
        assert_eq!(
            engine.take_layer_mutations()[&second].text.as_deref(),
            Some("2 0")
        );
    }

    #[test]
    fn a_script_changes_its_own_layer_when_another_has_the_same_name() {
        let mut engine = SceneScriptEngine::new((100, 100), &BTreeMap::new()).expect("engine");
        let hidden = ScriptLayerInfo {
            name: "Spiral".to_string(),
            visible: false,
            ..Default::default()
        };
        let shown = ScriptLayerInfo {
            name: format!("Spiral{LAYER_KEY_SEPARATOR}10"),
            ..Default::default()
        };
        engine.register_layer_snapshot(&hidden, None);
        engine.register_layer_snapshot(&shown, None);
        let source = "
            export function init() {
                thisLayer.text = thisLayer.name + thisScene.getLayerIndex('Spiral');
            }
            export function update(value) { return value; }";
        engine
            .compile_property(
                "Spiral.angles",
                source,
                None,
                &BTreeMap::new(),
                &ScriptValue::Bool(true),
                &shown,
            )
            .expect("script compiles");
        let changes = engine.take_layer_mutations();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[&shown.name].text.as_deref(), Some("Spiral0"));
        assert_eq!(changes[&shown.name].visible, None);
    }

    #[test]
    fn interactive_cursor_down_and_cross_layer_mutations_work() {
        let controller_script = r#"
'use strict';
let jumpVelocity = 0.0;
let initialPosition;
let pos;
let walkLayer;
let jumpLayer;
export function init() {
    initialPosition = thisLayer.origin;
    pos = thisLayer.origin;
    walkLayer = thisLayer;
    jumpLayer = thisScene.getLayer('vita_jump');
    localStorage.set('highscore', 7, localStorage.LOCATION_GLOBAL);
}
export function cursorDown(event) {
    if (walkLayer.visible) {
        jumpVelocity = 700;
        walkLayer.visible = false;
        jumpLayer.visible = true;
    }
}
export function update() {
    const dt = engine.frametime;
    if (jumpVelocity > 50.0) {
        pos.y += jumpVelocity * dt;
        jumpVelocity -= jumpVelocity * dt;
    }
    jumpLayer.origin = pos;
    walkLayer.origin = pos;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((343, 193), &props).expect("engine init");
        let walk_info = ScriptLayerInfo {
            name: "mario_walk_1".into(),
            origin: [107.0, 22.8, 0.0],
            visible: true,
            ..Default::default()
        };
        let jump_info = ScriptLayerInfo {
            name: "vita_jump".into(),
            origin: [68.0, 63.0, 0.0],
            visible: false,
            ..Default::default()
        };
        engine.register_layer_snapshot(&walk_info, None);
        engine.register_layer_snapshot(&jump_info, None);

        let (handle, _) = engine
            .compile_property(
                "mario_walk_1.visible",
                controller_script,
                None,
                &props,
                &ScriptValue::Bool(true),
                &walk_info,
            )
            .expect("compile controller");

        // Trigger jump via desktop click.
        let click = CursorHit {
            layer: "mario_walk_1".to_string(),
            local: [0.0; 2],
        };
        for event in [CursorEvent::Down, CursorEvent::Click] {
            engine.send_cursor_event(event, [150.0, 100.0, 0.0], std::slice::from_ref(&click));
        }
        let after_click = engine.take_layer_mutations();
        assert_eq!(after_click["mario_walk_1"].visible, Some(false));
        assert_eq!(after_click["vita_jump"].visible, Some(true));

        // Advance one frame and verify jump sprite rises upward.
        engine.begin_frame(
            1.0 / 30.0,
            1.0 / 30.0,
            &AudioSpectrumSnapshot::SILENT,
            [150.0, 100.0, 0.0],
        );
        let _ = engine.update_bool(handle, false);
        let after_tick = engine.take_layer_mutations();
        assert!(
            after_tick["vita_jump"].origin.is_some_and(|o| o[1] > 40.0),
            "expected jump sprite to rise upward, got {:?}",
            after_tick["vita_jump"].origin
        );
        assert!(engine.has_cursor_handlers());
    }

    #[test]
    fn scripts_place_the_layers_they_create_next_to_their_own() {
        let mut engine = SceneScriptEngine::new((100, 100), &BTreeMap::new()).expect("engine");
        // Two layers share a name, and one has none.
        engine.set_layer_order(["Spiral", "", "Spiral", "Bars"].into_iter());
        let info = ScriptLayerInfo {
            name: "Bars".to_string(),
            ..Default::default()
        };
        let source = "
            export function init() {
                const bar = thisScene.createLayer('models/bar.json');
                bar.alignment = 'bottom';
                thisScene.sortLayer(bar, thisScene.getLayerIndex(thisLayer));
            }
            export function update(value) { return value; }";
        engine
            .compile_property(
                "Bars.visible",
                source,
                None,
                &BTreeMap::new(),
                &ScriptValue::Bool(true),
                &info,
            )
            .expect("script compiles");
        let ops = engine.take_scene_ops().layer_ops;
        assert!(
            matches!(&ops[..], [ScriptLayerOp::Create { asset, .. }, ScriptLayerOp::Sort { index: 3, .. }] if asset == "models/bar.json"),
            "{ops:?}"
        );
        let changes = engine.take_layer_mutations();
        let bar = changes.values().next().expect("the new layer changed");
        assert_eq!(bar.alignment.as_deref(), Some("bottom"));
    }

    #[test]
    fn texture_animation_set_frame_reports_tex_frame_mutation() {
        let script = r#"
'use strict';
export function update(value) {
    thisLayer.getTextureAnimation().setFrame(1);
    return value;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let info = ScriptLayerInfo {
            name: "number.am.pm".into(),
            visible: true,
            ..Default::default()
        };
        engine.register_layer_snapshot(&info, None);
        let (handle, _) = engine
            .compile_property(
                "number.am.pm.visible",
                script,
                None,
                &props,
                &ScriptValue::Bool(true),
                &info,
            )
            .expect("compile setFrame script");
        assert!(!engine.has_cursor_handlers());
        let _ = engine.update_bool(handle, true);
        let muts = engine.take_layer_mutations();
        assert_eq!(muts["number.am.pm"].tex_frame, Some(1));
    }

    #[test]
    fn extended_we_scenescript_apis_work_without_throwing() {
        let script = r#"
'use strict';
import * as WEMath from 'WEMath';
import * as WEVector from 'WEVector';
export function init(value) {
    shared.greeting = 'ok';
    const tod = engine.timeOfDay;
    const fx = thisLayer.getEffect('blur');
    const anim = thisLayer.getAnimationLayer(0);
    const initLayer = thisScene.getInitialLayer('BG');
    const angle = WEVector.angleVector3(new Vec3(0, 90, 0));
    if (shared.greeting === 'ok'
        && tod >= 0.0 && tod < 1.0
        && fx && fx.visible === true
        && anim && anim.isPlaying()
        && initLayer && initLayer.name === 'BG'
        && engine.isDesktopDevice()
        && engine.isLandscape()
        && WEMath.fract(1.75) > 0.7
        && angle.z > 0.9) {
        return 42.0;
    }
    return -1.0;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let bg = ScriptLayerInfo {
            name: "BG".into(),
            ..Default::default()
        };
        engine.register_layer_snapshot(&bg, None);
        let (_h, init_val) = engine
            .compile_property(
                "BG.alpha",
                script,
                None,
                &props,
                &ScriptValue::Float(1.0),
                &bg,
            )
            .expect("compile extended API script");
        assert_eq!(init_val, ScriptValue::Float(42.0));
    }

    #[test]
    fn texture_animation_stop_and_play_control_spritesheet_frames() {
        let script = r#"
'use strict';
let started = false;
export function update(value) {
    const ani = thisLayer.getTextureAnimation();
    if (!started) {
        started = true;
        ani.stop();
        if (ani.frameCount !== 10 || Math.abs(ani.duration - 2.0) > 0.01) return false;
        engine.setTimeout(() => { ani.play(); }, 500);
    }
    return value;
}
"#;
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine init");
        let info = ScriptLayerInfo {
            name: "firework".into(),
            ..Default::default()
        };
        engine.register_layer_snapshot(&info, None);
        engine.set_layer_texture_animation("firework", 10, 2.0);
        let (handle, _) = engine
            .compile_property(
                "firework.visible",
                script,
                None,
                &props,
                &ScriptValue::Bool(true),
                &info,
            )
            .expect("compile firework script");

        let audio = AudioSpectrumSnapshot::default();
        engine.begin_frame(0.1, 0.1, &audio, [0.0; 3]);
        assert!(engine.update_bool(handle, true));
        // Stopped on frame 0 while waiting for 500ms timeout.
        let muts = engine.take_layer_mutations();
        assert_eq!(muts["firework"].tex_frame, Some(0));

        // Still stopped at t = 0.3s.
        engine.begin_frame(0.2, 0.3, &audio, [0.0; 3]);
        assert!(engine.update_bool(handle, true));
        assert!(engine.take_layer_mutations().is_empty());

        // Timer fires at t = 0.6s -> plays; advancing by 0.6s reaches frame 3 (0.6/2.0 * 10 = 3).
        engine.begin_frame(0.3, 0.6, &audio, [0.0; 3]);
        let _ = engine.update_bool(handle, true);
        let _ = engine.take_layer_mutations();
        engine.begin_frame(0.6, 1.2, &audio, [0.0; 3]);
        let muts2 = engine.take_layer_mutations();
        assert_eq!(muts2["firework"].tex_frame, Some(3));
    }

    #[test]
    fn locale_date_time_formatting_and_intl_datetimeformat_work_in_scenescript() {
        let props = BTreeMap::new();
        let mut engine = SceneScriptEngine::new((1920, 1080), &props).expect("engine");
        let script = r#"
export function update() {
    const d = new Date(2026, 11, 22, 14, 5, 9);
    const enDate = d.toLocaleDateString('en-US', { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
    const zhDate = d.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'long' });
    const time24 = d.toLocaleTimeString('en-US', { hour: '2-digit', minute: '2-digit', hour12: false });
    const time12 = d.toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit', hour12: true });
    const intlJa = new Intl.DateTimeFormat('ja-JP', { year: 'numeric', month: '2-digit', day: '2-digit', weekday: 'short' }).format(d);
    return [enDate, zhDate, time24, time12, intlJa].join(' | ');
}
"#;
        let info = ScriptLayerInfo::default();
        let (handle, _) = engine
            .compile_property(
                "DateClock.text",
                script,
                None,
                &props,
                &ScriptValue::String(String::new()),
                &info,
            )
            .expect("compile locale date script");
        let out = engine.update_string(handle, "");
        assert_eq!(
            out,
            "Tuesday, December 22, 2026 | 2026年十二月22日 星期二 | 14:05 | 2:05 PM | 2026/12/22 火"
        );
    }

    fn engine() -> SceneScriptEngine {
        SceneScriptEngine::new((100, 100), &BTreeMap::new()).expect("engine")
    }

    fn compile(
        engine: &mut SceneScriptEngine,
        target: ScriptTarget<'_>,
        source: &str,
        initial: &ScriptValue,
    ) -> ScriptHandle {
        let layer = ScriptLayerInfo {
            name: "Cover".to_string(),
            ..Default::default()
        };
        engine
            .compile_property_of(
                target,
                "test",
                source,
                None,
                &BTreeMap::new(),
                initial,
                &layer,
            )
            .expect("script compiles")
            .0
    }

    fn cover(shade: u8) -> Option<std::sync::Arc<frame_audio::MediaCover>> {
        let pixels = [shade, 0, 0, 255].repeat(4);
        frame_audio::MediaCover::from_rgba(2, 2, pixels).map(std::sync::Arc::new)
    }

    #[test]
    fn cover_event_is_sent_once_per_cover() {
        let mut engine = engine();
        let source = "
            let log = '';
            export function mediaThumbnailChanged(event) {
                log += event.hasThumbnail ? 'cover ' + event.primaryColor.x.toFixed(1) + ';' : 'none;';
            }
            export function mediaPropertiesChanged(event) { log += event.title + ';'; }
            export function mediaPlaybackChanged(event) { log += event.state + ';'; }
            export function update() { return log; }";
        let text = ScriptValue::String(String::new());
        let log = compile(&mut engine, ScriptTarget::default(), source, &text);
        assert!(engine.uses_media());

        // The first call describes everything, even if nothing is playing.
        let mut media = MediaMetadataSnapshot::default();
        engine.dispatch_media(&media);
        assert_eq!(engine.update_string(log, ""), ";none;0;");
        media.title = "A".to_string();
        media.cover = cover(255);
        media.state = frame_audio::MediaPlaybackState::Playing;
        engine.dispatch_media(&media);
        // The next track of the album has the same cover.
        media.title = "B".to_string();
        engine.dispatch_media(&media);
        media.state = frame_audio::MediaPlaybackState::Paused;
        engine.dispatch_media(&media);
        media.cover = cover(128);
        engine.dispatch_media(&media);
        assert_eq!(
            engine.update_string(log, ""),
            ";none;0;A;cover 1.0;1;B;2;cover 0.5;"
        );
    }

    #[test]
    fn scripts_play_the_timeline_of_their_property() {
        let mut engine = engine();
        let timeline = |owner: &str, property: &str, name: &str, leader| ScriptTimeline {
            owner: owner.to_string(),
            layer: String::new(),
            property: property.to_string(),
            name: name.to_string(),
            fps: 10.0,
            length: 20.0,
            mode: "single",
            starts_paused: true,
            leader,
            events: Vec::new(),
        };
        engine.add_timelines(&[
            timeline("Cover/effect", "multiply", "Blend Cover", 0),
            timeline("Cover", "alpha", "", 2),
            timeline("Cover", "origin", "Slide", 2),
        ]);
        let play = "
            export function mediaThumbnailChanged(event) { thisObject.getAnimation().play(); }";
        let target = |owner, property| ScriptTarget {
            owner,
            property,
            effect: None,
        };
        let one = ScriptValue::Float(1.0);
        compile(&mut engine, target("Cover/effect", "multiply"), play, &one);
        // `alpha` is linked to `origin`, so both move.
        compile(&mut engine, target("Cover", "alpha"), play, &one);
        let audio = AudioSpectrumSnapshot::SILENT;
        let frames_at = |engine: &mut SceneScriptEngine, time: f32| {
            engine.begin_frame(0.1, time, &audio, [0.0; 3]);
            engine.timeline_frames()
        };
        assert_eq!(frames_at(&mut engine, 5.0), [0.0; 3]);

        let mut media = MediaMetadataSnapshot {
            cover: cover(1),
            ..Default::default()
        };
        engine.dispatch_media(&media);
        assert_eq!(frames_at(&mut engine, 6.0), [10.0; 3]);
        assert_eq!(frames_at(&mut engine, 9.0), [20.0; 3]);
        // Once over, it starts again from the beginning.
        media.cover = cover(2);
        engine.dispatch_media(&media);
        assert_eq!(frames_at(&mut engine, 9.5), [5.0; 3]);

        let control = "
            export function update(value) {
                const slide = thisLayer.getAnimation('Slide');
                if (value === 1) slide.pause();
                if (value === 2) slide.setFrame(3);
                if (value === 3) slide.stop();
                return thisLayer.getAnimation('nothing').isPlaying() ? slide.getFrame() : -1;
            }";
        let control = compile(&mut engine, target("Cover", "scale"), control, &one);
        assert_eq!(engine.update_f32(control, 1.0), 5.0);
        assert_eq!(frames_at(&mut engine, 10.0), [10.0, 5.0, 5.0]);
        assert_eq!(engine.update_f32(control, 2.0), 3.0);
        assert_eq!(engine.update_f32(control, 3.0), 0.0);
    }

    #[test]
    fn scripts_are_told_when_a_timeline_reaches_an_event() {
        let timeline = |name: &str, mode, starts_paused, leader| ScriptTimeline {
            owner: format!("Cover/{name}"),
            layer: "Cover".to_string(),
            property: "point".to_string(),
            name: name.to_string(),
            fps: 10.0,
            length: 10.0,
            mode,
            starts_paused,
            leader,
            events: [0.0, 4.0, 10.0]
                .map(|frame| (frame, format!("{name}{frame}")))
                .to_vec(),
        };
        let told = |mode, times: &[f32]| {
            let mut engine = engine();
            engine.add_timelines(&[
                timeline("a", mode, false, 0),
                timeline("b", "loop", true, 1),
            ]);
            let source = "shared.told = '';
                export function animationEvent(event, value) {
                    shared.told += event.name + ' ';
                    if (event.frame === 4) return value / 2; }";
            let target = ScriptTarget {
                owner: "Cover",
                property: "alpha",
                effect: None,
            };
            compile(&mut engine, target, source, &ScriptValue::Float(1.0));
            for time in times {
                engine.begin_frame(0.1, *time, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
            }
            let alpha = engine.take_layer_mutations().remove("Cover");
            let told = engine.shared_values()["told"].clone();
            (
                told.as_str().unwrap_or_default().trim().to_string(),
                alpha.and_then(|changes| changes.alpha),
            )
        };
        // Each one once, and the last frame counts. The paused one says nothing.
        let (names, alpha) = told("single", &[0.1, 0.3, 0.5, 0.6, 1.5, 3.0]);
        assert_eq!(names, "a0 a4 a10");
        assert_eq!(alpha, Some(0.5));
        // The last frame of a loop is the first one of the next.
        let (names, _) = told("loop", &[0.1, 0.5, 0.9, 1.1, 1.5]);
        assert_eq!(names, "a0 a4 a0 a10 a4");
        // Back and forth: the frame 4 comes again at 16.
        let (names, _) = told("mirror", &[0.5, 1.2, 1.5, 1.7]);
        assert_eq!(names, "a0 a4 a10 a4");
    }

    #[test]
    fn scripts_read_the_bones_of_a_puppet() {
        let mut engine = engine();
        let source = "const about = () => [thisLayer.getBoneCount(), thisLayer.getBoneIndex('head'),
                thisLayer.getBoneIndex('tail'), thisLayer.getBoneParentIndex('head')].join();
            export function update(value) {
                shared.bones = about();
                if (value === 0) return value;
                const at = thisLayer.getBoneTransform('head').translation();
                const angle = thisLayer.getLocalBoneAngles(0).z;
                shared.head = [at.x, at.y, thisLayer.getLocalBoneOrigin(1).x, angle].map(Math.round);
                shared.angle = angle;
                return value; }";
        let script = compile(
            &mut engine,
            ScriptTarget::default(),
            source,
            &ScriptValue::Float(0.0),
        );
        engine.set_puppets(&[ScriptPuppet {
            layer: "Cover".to_string(),
            bones: vec![("hip".to_string(), -1), ("head".to_string(), 0)],
            clips: Vec::new(),
            animations: Vec::new(),
        }]);
        engine.update_f32(script, 0.0);
        assert_eq!(engine.shared_values()["bones"], "2,1,-1,0");
        assert_eq!(engine.take_scene_ops().read_puppets, None);

        // The layer is at (100, 50) and twice as big, and the hip turns the head to its left.
        let place = [
            2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 100.0, 50.0, 0.0, 1.0,
        ];
        let hip = [
            0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 0.0, 0.0, 1.0,
        ];
        let head = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 5.0, 0.0, 0.0, 1.0,
        ];
        engine.set_poses(&[ScriptPose {
            layer: "Cover",
            place,
            bones: vec![hip, head],
        }]);
        engine.update_f32(script, 1.0);
        let shared = engine.shared_values();
        assert_eq!(shared["head"], serde_json::json!([120, 60, 5, 2]));
        assert_eq!(
            shared["angle"].as_f64().unwrap() as f32,
            std::f32::consts::FRAC_PI_2
        );
        let read = Some(vec!["Cover".to_string()]);
        assert_eq!(engine.take_scene_ops().read_puppets, read);
        engine.update_f32(script, 1.0);
        assert_eq!(engine.take_scene_ops().read_puppets, None);
    }

    #[test]
    fn scripts_show_and_hide_the_effect_they_belong_to() {
        let mut engine = engine();
        // From a media player of the Workshop: shows the last cover for a second.
        let source = "
            let cancel;
            export function mediaThumbnailChanged(event) {
                if (cancel) { cancel(); cancel = undefined; }
                thisObject.visible = event.hasThumbnail;
                if (event.hasThumbnail) {
                    cancel = engine.setTimeout(() => { thisObject.visible = false; }, 1000);
                }
            }
            export function init() { thisLayer.alpha = thisLayer.visible ? 0.5 : 0; }";
        let effect = engine.add_effect("Cover", 0, false);
        let target = ScriptTarget {
            owner: "Cover/effect",
            property: "visible",
            effect: Some(effect),
        };
        let script = compile(&mut engine, target, source, &ScriptValue::Bool(false));
        // The layer itself stays visible.
        let changes = engine.take_layer_mutations();
        assert_eq!(changes["Cover"].visible, None);
        assert_eq!(changes["Cover"].alpha, Some(0.5));

        let audio = AudioSpectrumSnapshot::SILENT;
        let shown_at = |engine: &mut SceneScriptEngine, time: f32| {
            engine.begin_frame(0.1, time, &audio, [0.0; 3]);
            engine.update_effect(script, effect)
        };
        assert!(!shown_at(&mut engine, 0.0));
        engine.dispatch_media(&MediaMetadataSnapshot {
            cover: cover(1),
            ..Default::default()
        });
        assert!(shown_at(&mut engine, 0.5));
        assert!(!shown_at(&mut engine, 1.5));

        let blink = "export function update(value) { return !value; }";
        let blink = compile(&mut engine, target, blink, &ScriptValue::Bool(false));
        assert!(engine.update_effect(blink, effect));
        assert!(!engine.update_effect(blink, effect));
    }

    #[test]
    fn the_clock_reads_zero_while_a_scene_loads() {
        let mut engine = engine();
        engine.hold_scripts();
        let no_props = BTreeMap::new();
        let (initial, layer) = (ScriptValue::Float(1.0), ScriptLayerInfo::default());
        let (script, _) = engine
            .compile_property(
                "Layer.alpha",
                "let atInit = -1;
                export function init() { atInit = engine.timeOfDay; }
                export function update() { return atInit === 0 && engine.timeOfDay > 0 ? 2 : -1; }",
                None,
                &no_props,
                &initial,
                &layer,
            )
            .expect("script");
        engine.start_scripts();
        // At exactly midnight the clock itself reads 0, which the script cannot tell apart.
        assert_eq!(engine.update_f32(script, 1.0), 2.0);
    }

    #[test]
    fn held_scripts_start_when_all_of_them_are_loaded() {
        let mut engine = engine();
        engine.hold_scripts();
        let mut compile = |source: &str| {
            let no_props = BTreeMap::new();
            let (initial, layer) = (ScriptValue::Float(1.0), ScriptLayerInfo::default());
            engine
                .compile_property("Layer.alpha", source, None, &no_props, &initial, &layer)
                .expect("script")
                .0
        };
        let first = compile("export function init(value) { shared.first = 5; return value + 1; }");
        // Workshop 2887099508: a script empties `shared` while it loads.
        let second = compile("shared.first = 0; export function init() { return shared.first; }");
        let needed = compile(
            "let ready; export function init() { ready = true; }
            export function update() { return ready ? 3 : -1; }",
        );
        let broken = compile("export function init() { nothing(); }");
        let silent = compile("export function init() {} export function cursorClick() {}");
        assert_eq!(
            engine.update_f32(needed, 1.0),
            3.0,
            "it starts if it is needed"
        );
        engine.start_scripts();
        assert_eq!(engine.update_f32(first, 1.0), 2.0);
        assert_eq!(engine.update_f32(first, 7.0), 7.0, "only the first time");
        assert_eq!(engine.update_f32(second, 1.0), 5.0);
        assert_eq!(engine.update_f32(broken, 1.0), 1.0);
        // The value that a timeline gave to the property meanwhile is kept.
        assert_eq!(engine.update_f32(silent, 0.25), 0.25);
    }

    #[test]
    fn a_scene_finds_the_animations_of_its_layers() {
        let mut engine = engine();
        engine.add_timelines(&[ScriptTimeline {
            owner: "Title".to_string(),
            layer: String::new(),
            property: "alpha".to_string(),
            name: "fade".to_string(),
            fps: 30.0,
            length: 30.0,
            mode: "single",
            starts_paused: true,
            leader: 0,
            events: Vec::new(),
        }]);
        let (_, found) = engine
            .compile_property(
                "Other.alpha",
                "export function init() {
                    if (thisScene.getAnimation('nothing') !== null) return -1;
                    thisScene.getAnimation('fade').play();
                    return thisScene.getAnimation('alpha').isPlaying() ? 1 : 0; }",
                None,
                &BTreeMap::new(),
                &ScriptValue::Float(0.0),
                &ScriptLayerInfo::default(),
            )
            .expect("script");
        assert_eq!(found, ScriptValue::Float(1.0));
    }

    #[test]
    fn only_scripts_with_renamed_variables_are_obfuscated() {
        assert!(!is_obfuscated(
            "const color = 0x_ff; let a_0x1 = 1; // _0x1"
        ));
        let names: String = (0..12).map(|i| format!("var _0x4864a{i}=1;")).collect();
        assert!(is_obfuscated(&names));
    }

    #[test]
    fn scripts_read_the_values_of_timelines_without_changing_them() {
        let mut engine = engine();
        engine.register_layer_snapshot(
            &ScriptLayerInfo {
                name: "Guide".to_string(),
                ..Default::default()
            },
            None,
        );
        let (handle, _) = engine
            .compile_property(
                "Text.alpha",
                "export function update() {
                    const guide = thisScene.getLayer('Guide');
                    return guide.visible ? -1 : guide.origin.x + guide.alpha; }",
                None,
                &BTreeMap::new(),
                &ScriptValue::Float(0.0),
                &ScriptLayerInfo::default(),
            )
            .expect("script");
        let values = ScriptLayerChanges {
            origin: Some([30.0, 0.0, 0.0]),
            alpha: Some(0.5),
            visible: Some(false),
            ..Default::default()
        };
        engine.set_layer_values("Guide", &values);
        assert_eq!(engine.update_f32(handle, 0.0), 30.5);
        assert!(engine.take_layer_mutations().is_empty());
    }

    #[test]
    fn cursor_events_reach_only_the_layers_they_are_for() {
        let mut engine = engine();
        let click = "export function cursorClick(event) {
            const { localPosition: local, worldPosition: world } = event;
            shared[thisLayer.name] = [local.x, local.y, world.x, thisLayer.size.x]; }";
        let idle = "export function update(value) { return value; }";
        for (name, source) in [("Open", click), ("Close", click), ("Picture", idle)] {
            let layer = ScriptLayerInfo {
                name: name.to_string(),
                ..Default::default()
            };
            let initial = ScriptValue::Float(0.0);
            engine
                .compile_property(name, source, None, &BTreeMap::new(), &initial, &layer)
                .expect("script");
        }
        engine.set_layer_sizes(&[("Open", [8.0, 4.0]), ("Close", [6.0, 2.0])]);
        let listening = engine.cursor_layers();
        assert_eq!(listening, ["Open", "Close"].map(String::from).into());

        let hit = CursorHit {
            layer: "Close".to_string(),
            local: [3.0, 1.0],
        };
        engine.send_cursor_event(
            CursorEvent::Down,
            [10.0, 20.0, 0.0],
            std::slice::from_ref(&hit),
        );
        assert!(engine.shared_values().is_empty());
        engine.send_cursor_event(CursorEvent::Click, [10.0, 20.0, 0.0], &[hit]);
        let expected = serde_json::json!({ "Close": [3, 1, 10, 6] });
        assert_eq!(JsonValue::Object(engine.shared_values()), expected);
    }

    #[test]
    fn scripts_play_the_animation_layers_of_a_puppet() {
        let mut engine = engine();
        let source = "export function update(step) {
            const idle = thisLayer.getAnimationLayer('Idle');
            if (step === 1) idle.visible = true;
            if (step === 2) idle.pause();
            if (step === 3) {
                const turn = thisLayer.playSingleAnimation('Turn');
                turn.addEndedCallback(() => { shared.ended = thisLayer.getAnimationLayerCount(); });
            }
            const missing = [thisLayer.getAnimationLayer(5), thisLayer.playSingleAnimation('Fly')];
            return missing.every((found) => found === null) ? idle.getFrame() : -1; }";
        let script = compile(
            &mut engine,
            ScriptTarget::default(),
            source,
            &ScriptValue::Float(0.0),
        );
        let clip = |id, name: &str, length, mode| ScriptClip {
            id,
            name: name.to_string(),
            fps: 10.0,
            length,
            mode,
        };
        engine.set_puppets(&[ScriptPuppet {
            layer: "Cover".to_string(),
            bones: Vec::new(),
            clips: vec![
                clip(1, "Breath", 16.0, "loop"),
                clip(2, "Turn", 10.0, "single"),
            ],
            animations: vec![ScriptAnimationLayer {
                source: 4,
                clip: 1,
                name: "Idle".to_string(),
                rate: 2.0,
                blend: 1.0,
                visible: false,
                additive: false,
            }],
        }]);
        let mut step = |time: f32, step: f32| {
            engine.begin_frame(0.1, time, &AudioSpectrumSnapshot::SILENT, [0.0; 3]);
            let frame = engine.update_f32(script, step);
            let mut changes = engine.take_layer_mutations();
            let animations = changes.remove("Cover").and_then(|c| c.animations);
            (frame, animations, engine.shared_values())
        };
        // A hidden layer does not advance.
        assert_eq!(step(1.0, 0.0), (0.0, None, Default::default()));
        let idle = ScriptAnimation {
            source: Some(4),
            clip: 1,
            additive: false,
            controlled: true,
            visible: true,
            blend: None,
            frame: 0.0,
            speed: 20.0,
            since: 2.0,
            once: false,
            fades: [0.0; 2],
        };
        assert_eq!(step(2.0, 1.0).1, Some(vec![idle.clone()]));
        assert_eq!(step(2.5, 0.0).0, 10.0);
        let (frame, animations, _) = step(3.0, 2.0);
        let paused = ScriptAnimation {
            frame: 20.0,
            speed: 0.0,
            since: 3.0,
            ..idle
        };
        assert_eq!((frame, animations), (4.0, Some(vec![paused.clone()])));
        let turn = ScriptAnimation {
            source: None,
            clip: 2,
            blend: Some(1.0),
            speed: 10.0,
            since: 4.0,
            frame: 0.0,
            once: true,
            fades: [0.5; 2],
            ..paused.clone()
        };
        let paused_at = |since| ScriptAnimation {
            since,
            ..paused.clone()
        };
        assert_eq!(step(4.0, 3.0).1, Some(vec![paused_at(4.0), turn]));
        // It is removed when it ends.
        assert_eq!(step(4.9, 0.0).1, None);
        let (_, animations, shared) = step(5.0, 0.0);
        assert_eq!(animations, Some(vec![paused_at(5.0)]));
        assert_eq!(shared["ended"], 1);
    }

    #[test]
    fn scripts_switch_effects_clicks_and_the_parallax() {
        let mut engine = engine();
        let layer = ScriptLayerInfo {
            name: "Cover".to_string(),
            effects: Some(vec![("Blush".to_string(), false), (String::new(), true)]),
            ..Default::default()
        };
        engine.register_layer_snapshot(&layer, None);
        let parallax = ScriptParallax {
            enabled: true,
            amount: 0.5,
            delay: 0.25,
            mouse_influence: 1.0,
        };
        engine.set_parallax(&parallax);
        let source = "export function update(on) {
            if (thisLayer.getEffect('Glow') !== null || thisLayer.getEffectCount() !== 2) return -1;
            thisLayer.getEffect('Blush').visible = on;
            thisLayer.getEffect(1).visible = !on;
            if (on) { thisLayer.solid = false; thisScene.cameraparallaxmouseinfluence = 0; }
            return thisScene.cameraparallaxamount; }";
        let script = compile(
            &mut engine,
            ScriptTarget::default(),
            source,
            &ScriptValue::Float(0.0),
        );
        assert_eq!(engine.update_f32(script, 0.0), 0.5);
        assert_eq!(engine.take_layer_mutations(), HashMap::new());
        assert_eq!(engine.take_scene_ops().parallax, None);
        engine.update_f32(script, 1.0);
        let changes = &engine.take_layer_mutations()["Cover"];
        assert_eq!(changes.effects, Some(vec![true, false]));
        assert_eq!(changes.solid, Some(false));
        let still = ScriptParallax {
            mouse_influence: 0.0,
            ..parallax
        };
        assert_eq!(engine.take_scene_ops().parallax, Some(still));
    }

    #[test]
    fn scripts_read_and_change_the_static_camera() {
        let mut engine = engine();
        let camera = ScriptCamera {
            eye: [1.0, 2.0, 3.0],
            center: [4.0, 5.0, 6.0],
            up: [0.0, 1.0, 0.0],
            zoom: 3.0,
        };
        engine.set_camera(&camera);
        let source = "export function update(value) {
            const camera = thisScene.getCameraTransforms();
            if (thisScene.setCameraTransforms(null) || thisScene.setCameraTransforms(7)) return -1;
            camera.eye.x += 10;
            const kept = { center: 'nowhere', zoom: NaN };
            const changed = thisScene.setCameraTransforms({ eye: camera.eye, ...kept });
            return changed ? thisScene.getInitialCameraTransforms().eye.x : -2; }";
        let (handle, _) = engine
            .compile_property(
                "Guide.visible",
                source,
                None,
                &BTreeMap::new(),
                &ScriptValue::Float(0.0),
                &ScriptLayerInfo::default(),
            )
            .expect("script");
        assert_eq!(engine.update_f32(handle, 0.0), 1.0);
        let moved = ScriptCamera {
            eye: [11.0, 2.0, 3.0],
            ..camera
        };
        assert_eq!(engine.take_scene_ops().camera, Some(moved));
        assert_eq!(engine.take_scene_ops().camera, None);
    }

    #[test]
    fn scripts_only_report_what_they_change_and_read_what_others_compute() {
        let mut engine = engine();
        let layer = |name: &str| ScriptLayerInfo {
            name: name.to_string(),
            origin: [10.0, 0.0, 0.0],
            ..Default::default()
        };
        engine.register_layer_snapshot(&layer("Group"), None);
        engine.register_layer_snapshot(&layer("Cover"), Some("Group"));
        let mut compile_for = |name: &str, property: &str, source: &str, initial: &ScriptValue| {
            let target = ScriptTarget {
                owner: name,
                property,
                effect: None,
            };
            let compiled = engine.compile_property_of(
                target,
                name,
                source,
                None,
                &BTreeMap::new(),
                initial,
                &layer(name),
            );
            compiled.expect("script compiles").0
        };
        let grow = compile_for(
            "Group",
            "scale",
            "export function update(value) { return new Vec3(value.x + 1, 1, 1); }",
            &ScriptValue::Vec3([1.0; 3]),
        );
        let follow = compile_for(
            "Cover",
            "alpha",
            "export function update() {
                const group = thisLayer.getParent();
                group.visible = group.getChildren().length === 2;
                return thisLayer.getTransformMatrix().m[12] / 100;
            }",
            &ScriptValue::Float(0.0),
        );
        let audio = AudioSpectrumSnapshot::SILENT;
        engine.begin_frame(0.1, 0.1, &audio, [0.0; 3]);
        assert_eq!(engine.update_vec3(grow, [2.0, 1.0, 1.0]), [3.0, 1.0, 1.0]);
        // 10 of the group plus 10 of the cover, which the group makes 3 times bigger.
        assert!((engine.update_f32(follow, 0.0) - 0.4).abs() < 1e-5);
        let changes = engine.take_layer_mutations();
        assert_eq!(changes.len(), 1);
        let expected = ScriptLayerChanges {
            visible: Some(false),
            ..Default::default()
        };
        assert_eq!(changes["Group"], expected);
        assert!(engine.take_layer_mutations().is_empty());
    }
}
