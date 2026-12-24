//! Clean-room Wallpaper Engine `.mdl` puppet skeletal animation & GPU skinning evaluator (Stage S5).
//!
//! Evaluates `MDLS` bind-pose inverse matrices, `default_local_poses` (which assemble detached
//! sprite-atlas parts onto the character), and `MDLA` keyframe clips driven by `scene.json`
//! `animationlayers`, packing `mat4x3` skinning matrices in GLSL `std140` layout (`64` bytes/bone)
//! for `uniform mat4x3 g_Bones[BONECOUNT]`.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};

use frame_pkg::{
    MdlAnimation, MdlAnimationMode, MdlAttachment, MdlBoneKeyframe, MdlControllerKind, MdlFile,
    MdlMorphs, MdlSkeleton,
};
use frame_script::{ScriptAnimation, ScriptAnimationLayer, ScriptClip, ScriptPuppet};
use serde_json::Value;

/// Decomposed local bone transform (`T * Rz * Ry * Rx * S`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneTrs {
    /// Local translation `[tx, ty, tz]`.
    pub pos: [f32; 3],
    /// Local Euler XYZ rotation `[rx, ry, rz]` in radians.
    pub rot: [f32; 3],
    /// Local scale `[sx, sy, sz]`.
    pub scale: [f32; 3],
}

impl Default for BoneTrs {
    fn default() -> Self {
        Self {
            pos: [0.0; 3],
            rot: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

#[derive(Debug, Clone)]
enum BlendCurve {
    Constant(f32),
    Timeline {
        fps: f32,
        length: f32,
        mode: MdlAnimationMode,
        /// Sorted `(frame, value)` keyframes from `blend.animation.c0`.
        keys: Vec<(f32, f32)>,
    },
}

impl BlendCurve {
    fn eval(&self, time_sec: f32) -> f32 {
        match self {
            Self::Constant(v) => *v,
            Self::Timeline {
                fps,
                length,
                mode,
                keys,
            } => {
                if keys.is_empty() {
                    return 0.0;
                }
                if keys.len() == 1 || *length <= 0.0 || *fps <= 0.0 {
                    return keys[0].1;
                }
                let frame = wrap_frame(time_sec * fps, *length, *mode);
                if frame <= keys[0].0 {
                    return keys[0].1;
                }
                if let Some(last) = keys.last()
                    && frame >= last.0
                {
                    return last.1;
                }
                for pair in keys.windows(2) {
                    let (f0, v0) = pair[0];
                    let (f1, v1) = pair[1];
                    if frame >= f0 && frame <= f1 {
                        let span = (f1 - f0).max(1e-6);
                        let t = ((frame - f0) / span).clamp(0.0, 1.0);
                        return v0 + (v1 - v0) * t;
                    }
                }
                keys[0].1
            }
        }
    }
}

impl BoneTrs {
    /// Goes to where `track` has it in the frame of `layer`, or adds what it changes from `rest`.
    fn follow(&mut self, track: &[MdlBoneKeyframe], rest: &Self, layer: &ActiveLayer<'_>) {
        let Some(keyframe) = sample_track(track, layer.frame) else {
            return;
        };
        let mix = |value: &mut [f32; 3], keyframe: [f32; 3], rest: [f32; 3]| {
            for axis in 0..3 {
                let from = if layer.additive { rest } else { *value };
                value[axis] += (keyframe[axis] - from[axis]) * layer.weight;
            }
        };
        mix(&mut self.pos, keyframe.position, rest.pos);
        mix(&mut self.rot, keyframe.rotation, rest.rot);
        mix(&mut self.scale, keyframe.scale, rest.scale);
    }
}

#[derive(Debug, Clone)]
struct PuppetAnimLayer {
    source_index: usize,
    name: String,
    animation_id: u32,
    additive: bool,
    /// Scripts can show it later if it is not.
    visible: bool,
    rate: f32,
    blend: BlendCurve,
}

/// A limb of three bones, such as thigh, shin and foot, that inverse kinematics bends to keep the last
/// one on a target.
#[derive(Debug, Clone)]
struct Limb {
    bones: [usize; 3],
    /// Controller that the last bone stays on.
    target: usize,
    /// Controller on the side towards which the limb bends.
    orientation: Option<usize>,
    /// "Rotate when overstretched": how far past its reach a target has to be for the last bone to
    /// point at it.
    stretch: Option<f32>,
}

/// A clip that moves the puppet at some moment.
struct ActiveLayer<'a> {
    clip: &'a MdlAnimation,
    additive: bool,
    /// How much it counts, up to 1.
    weight: f32,
    frame: f32,
}

#[derive(Debug, Clone)]
struct PuppetScratch {
    cur_trs: Vec<BoneTrs>,
    cur_controllers: Vec<BoneTrs>,
    local_mats: Vec<[f32; 16]>,
    world_pose: Vec<[f32; 16]>,
    visit_state: Vec<u8>,
    out_bytes: Vec<u8>,
    /// Cached `time_sec.to_bits()` for the last un-overridden `world_pose` evaluation,
    /// avoiding duplicate skeletal traversal when both skinning and attachments query the same frame.
    cached_pose_time_bits: Option<u32>,
}

/// Runtime skeletal rig evaluator for a skinned `.mdl` puppet layer.
#[derive(Debug, Clone)]
pub struct PuppetRig {
    names: Vec<String>,
    parents: Vec<i32>,
    inv_bind_world: Vec<[f32; 16]>,
    default_local_trs: Vec<BoneTrs>,
    limbs: Vec<Limb>,
    /// The controllers of the limbs at rest, in model space.
    default_controllers: Vec<BoneTrs>,
    attachments: Vec<MdlAttachment>,
    animations: HashMap<u32, MdlAnimation>,
    layers: Vec<PuppetAnimLayer>,
    scratch: RefCell<PuppetScratch>,
    /// Playback position in seconds of the layers whose speed a script controls. Kept apart from
    /// `scratch`, which stays borrowed while a mesh is drawn with its bones.
    layer_times: RefCell<Vec<Option<f32>>>,
    /// The animation layers once a script has changed any of them. Kept apart for the same reason.
    scripted: RefCell<Option<Vec<ScriptAnimation>>>,
    /// Shapes the clips can blend the mesh into.
    morphs: Option<MdlMorphs>,
    /// Whether any clip fades a bone. Checked once: it reads every frame of every clip.
    fades_bones: OnceCell<bool>,
}

impl PuppetRig {
    /// Builds a [`PuppetRig`] from a parsed [`MdlFile`] and its `scene.json` `animationlayers`.
    ///
    /// Returns `None` if the `.mdl` carries no skeleton or zero bones.
    #[must_use]
    pub fn from_mdl(
        mdl: &MdlFile,
        anim_layers_json: &[Value],
        user_props: &BTreeMap<String, Value>,
    ) -> Option<Self> {
        let skel = mdl.skeleton.as_ref()?;
        let bone_count = skel.bones.len();
        if bone_count == 0 {
            return None;
        }

        let parents: Vec<i32> = skel.bones.iter().map(|b| b.parent).collect();
        let bind_locals: Vec<[f32; 16]> = skel.bones.iter().map(|b| b.bind_local_matrix).collect();
        let bind_world = compute_world_matrices(&parents, &bind_locals);
        let inv_bind_world: Vec<[f32; 16]> = bind_world.iter().map(invert_mat4).collect();

        // Use `default_local_poses` (the assembled character pose) when present; fall back to bind pose.
        let default_locals = skel
            .default_local_poses
            .as_ref()
            .filter(|poses| poses.len() == bone_count)
            .unwrap_or(&bind_locals);
        let default_local_trs: Vec<BoneTrs> =
            default_locals.iter().map(decompose_mat4_trs).collect();

        let default_world = compute_world_matrices(&parents, default_locals);
        let default_controllers = skel.controllers.iter().enumerate();
        let default_controllers: Vec<BoneTrs> = default_controllers
            .map(|(index, controller)| {
                let mut tracks = mdl
                    .animations
                    .iter()
                    .filter_map(|clip| clip.controller_tracks.get(index));
                // A clip that leaves it alone holds its place in the assembled pose.
                let at_rest = tracks.find(|track| track.excluded);
                let end = default_world.get(controller.bone as usize);
                match (at_rest.and_then(|track| track.keyframes.first()), end) {
                    (Some(keyframe), _) => BoneTrs {
                        pos: keyframe.position,
                        rot: keyframe.rotation,
                        scale: keyframe.scale,
                    },
                    (None, Some(end)) if controller.kind == MdlControllerKind::Target => {
                        decompose_mat4_trs(end)
                    }
                    _ => decompose_mat4_trs(&controller.bind_matrix),
                }
            })
            .collect();

        let mut animations = HashMap::with_capacity(mdl.animations.len());
        for anim in &mdl.animations {
            animations.insert(anim.id, anim.clone());
        }

        let mut layers = Vec::new();
        for (source_index, entry) in anim_layers_json.iter().enumerate() {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let visible = obj
                .get("visible")
                .map(|v| resolve_bool_val(v, user_props, true))
                .unwrap_or(true);
            let Some(anim_id) = obj
                .get("animation")
                .and_then(Value::as_u64)
                .map(|id| id as u32)
            else {
                continue;
            };
            let additive = obj
                .get("additive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let rate = obj
                .get("rate")
                .map(|v| resolve_f32_val(v, user_props, 1.0))
                .unwrap_or(1.0);
            let blend = obj
                .get("blend")
                .map(|v| parse_blend_curve(v, user_props))
                .unwrap_or(BlendCurve::Constant(1.0));
            let name = obj.get("name").and_then(Value::as_str).unwrap_or_default();
            layers.push(PuppetAnimLayer {
                source_index,
                name: name.to_string(),
                animation_id: anim_id,
                additive,
                visible,
                rate,
                blend,
            });
        }

        Some(Self {
            names: skel.bones.iter().map(|b| b.name.clone()).collect(),
            parents,
            inv_bind_world,
            default_local_trs,
            limbs: find_limbs(skel),
            default_controllers,
            attachments: mdl.attachments.clone(),
            animations,
            layers,
            scratch: RefCell::new(PuppetScratch {
                cur_trs: vec![BoneTrs::default(); bone_count],
                cur_controllers: Vec::new(),
                local_mats: vec![identity_mat4(); bone_count],
                world_pose: vec![identity_mat4(); bone_count],
                visit_state: vec![0u8; bone_count],
                out_bytes: vec![0u8; bone_count * 64],
                cached_pose_time_bits: None,
            }),
            layer_times: RefCell::default(),
            scripted: RefCell::default(),
            morphs: mdl.morphs.clone(),
            fades_bones: OnceCell::new(),
        })
    }

    /// Plays an animation layer at `seconds` instead of at the scene time multiplied by its rate.
    pub fn set_layer_time(&self, layer_idx: usize, seconds: f32) {
        let mut times = self.layer_times.borrow_mut();
        if times.len() < self.layers.len() {
            times.resize(self.layers.len(), None);
        }
        if let Some(slot) = times.get_mut(layer_idx) {
            *slot = Some(seconds);
            self.scratch.borrow_mut().cached_pose_time_bits = None;
        }
    }

    fn layer_time(&self, layer_idx: usize) -> Option<f32> {
        self.layer_times.borrow().get(layer_idx).copied().flatten()
    }

    /// What scripts can do with the puppet of `layer`.
    #[must_use]
    pub fn describe(&self, layer: &str) -> ScriptPuppet {
        let clips = self.animations.values().map(|clip| ScriptClip {
            id: clip.id,
            name: clip.name.clone(),
            fps: clip.fps,
            length: clip.frame_count as f32,
            mode: match clip.mode {
                MdlAnimationMode::Loop => "loop",
                MdlAnimationMode::Mirror => "mirror",
                MdlAnimationMode::Single => "single",
            },
        });
        let playable = |layer: &&PuppetAnimLayer| self.animations.contains_key(&layer.animation_id);
        let animations = self.layers.iter().filter(playable);
        ScriptPuppet {
            layer: layer.to_string(),
            bones: std::iter::zip(&self.names, &self.parents)
                .map(|(name, parent)| (name.clone(), *parent))
                .collect(),
            clips: clips.collect(),
            animations: animations
                .map(|layer| ScriptAnimationLayer {
                    source: layer.source_index,
                    clip: layer.animation_id,
                    name: layer.name.clone(),
                    rate: layer.rate,
                    blend: layer.blend.eval(0.0),
                    visible: layer.visible,
                    additive: layer.additive,
                })
                .collect(),
        }
    }

    /// The clips that move the puppet at `time_sec`, with the frame and the weight of each.
    #[must_use]
    pub fn active_clips(&self, time_sec: f32) -> Vec<(&str, f32, f32)> {
        self.active_layers(time_sec, &[])
            .map(|layer| (layer.clip.name.as_str(), layer.frame, layer.weight))
            .collect()
    }

    /// Plays the animation layers as scripts say from now on.
    pub fn set_animations(&self, animations: Vec<ScriptAnimation>) {
        self.scripted.replace(Some(animations));
        self.scratch.borrow_mut().cached_pose_time_bits = None;
    }

    /// The clips that move the puppet at `time_sec`, in the order they are applied.
    fn active_layers<'a>(
        &'a self,
        time_sec: f32,
        blend_overrides: &'a [Option<f32>],
    ) -> impl Iterator<Item = ActiveLayer<'a>> {
        let scripted = self.scripted.borrow().as_ref().map(Vec::len);
        (0..scripted.unwrap_or(self.layers.len()))
            .filter_map(move |index| {
                if scripted.is_none() {
                    return self.scene_layer(index, time_sec, blend_overrides);
                }
                let animations = self.scripted.borrow();
                self.scripted_layer(&animations.as_ref()?[index], time_sec, blend_overrides)
            })
            .filter(|layer| layer.weight > 1e-5)
    }

    /// An animation layer that plays as the scene says.
    fn scene_layer(
        &self,
        index: usize,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) -> Option<ActiveLayer<'_>> {
        let layer = &self.layers[index];
        let clip = self.animations.get(&layer.animation_id)?;
        layer.visible.then(|| ActiveLayer {
            clip,
            additive: layer.additive,
            weight: self.layer_weight(index, time_sec, blend_overrides),
            frame: Self::clip_frame(layer, clip, self.layer_time(index), time_sec),
        })
    }

    fn layer_weight(&self, index: usize, time_sec: f32, blend_overrides: &[Option<f32>]) -> f32 {
        let scripted = blend_overrides.get(index).copied().flatten();
        scripted
            .unwrap_or_else(|| self.layers[index].blend.eval(time_sec))
            .clamp(0.0, 1.0)
    }

    /// An animation layer that a script controls or has added.
    fn scripted_layer(
        &self,
        animation: &ScriptAnimation,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) -> Option<ActiveLayer<'_>> {
        let index = animation
            .source
            .and_then(|source| self.layers.iter().position(|l| l.source_index == source));
        if !animation.controlled {
            return self.scene_layer(index?, time_sec, blend_overrides);
        }
        let clip = self.animations.get(&animation.clip)?;
        let length = clip.frame_count as f32;
        let played = animation.frame + (time_sec - animation.since).max(0.0) * animation.speed;
        let mode = if animation.once {
            MdlAnimationMode::Single
        } else {
            clip.mode
        };
        let fade = |frames: f32, seconds: f32| {
            if seconds > 0.0 {
                (frames / (seconds * clip.fps.max(1e-3))).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        let [fade_in, fade_out] = animation.fades;
        let mut shown = fade(played, fade_in);
        if mode == MdlAnimationMode::Single {
            shown = shown.min(fade(length - played, fade_out));
        }
        let weight = match (animation.blend, index) {
            (Some(blend), _) => blend.clamp(0.0, 1.0),
            (None, Some(index)) => self.layer_weight(index, time_sec, blend_overrides),
            (None, None) => 1.0,
        };
        animation.visible.then(|| ActiveLayer {
            clip,
            additive: animation.additive,
            weight: weight * shown,
            frame: wrap_frame(played, length, mode),
        })
    }

    /// Frame of `layer`'s clip at `time_sec`.
    fn clip_frame(
        layer: &PuppetAnimLayer,
        clip: &MdlAnimation,
        own_time: Option<f32>,
        time_sec: f32,
    ) -> f32 {
        if clip.frame_count == 0 {
            return 0.0;
        }
        let seconds = own_time.unwrap_or(time_sec * layer.rate);
        wrap_frame(
            seconds * clip.fps.max(0.0),
            clip.frame_count as f32,
            clip.mode,
        )
    }

    /// Number of bones in the skeleton (`BONECOUNT`).
    #[must_use]
    pub fn bone_count(&self) -> usize {
        self.parents.len()
    }

    /// Transform of each bone from its parent at `time_sec`.
    #[must_use]
    pub fn bone_transforms(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) -> Vec<[f32; 16]> {
        let mut sc = self.scratch.borrow_mut();
        self.ensure_world_pose(&mut sc, time_sec, blend_overrides);
        sc.local_mats.clone()
    }

    /// Returns `true` if this rig carries any named `MDAT` attachment points.
    #[must_use]
    pub fn has_attachments(&self) -> bool {
        !self.attachments.is_empty()
    }

    /// Evaluates the model-space column-major `4×4` transform of the named `MDAT` attachment
    /// (`W_pose[bone_index](t) * local_matrix`) at `time_sec`.
    #[must_use]
    pub fn evaluate_attachment_mat4(
        &self,
        name: &str,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) -> Option<[f32; 16]> {
        let att = self
            .attachments
            .iter()
            .find(|a| a.name == name)
            .or_else(|| {
                self.attachments
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(name))
            })?;
        let mut sc = self.scratch.borrow_mut();
        self.ensure_world_pose(&mut sc, time_sec, blend_overrides);
        let bi = att.bone_index as usize;
        if bi < sc.world_pose.len() {
            Some(mul_mat4(&sc.world_pose[bi], &att.local_matrix))
        } else {
            Some(att.local_matrix)
        }
    }

    fn ensure_world_pose(
        &self,
        sc: &mut PuppetScratch,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) {
        let has_overrides = blend_overrides.iter().any(Option::is_some);
        let time_bits = time_sec.to_bits();
        if !has_overrides && sc.cached_pose_time_bits == Some(time_bits) {
            return;
        }

        let bone_count = self.parents.len();
        sc.cur_trs.copy_from_slice(&self.default_local_trs);
        sc.cur_controllers.clone_from(&self.default_controllers);

        for layer in self.active_layers(time_sec, blend_overrides) {
            let clip = layer.clip;
            let moved = std::iter::zip(&mut sc.cur_trs, &self.default_local_trs);
            for (index, ((bone, rest), track)) in moved.zip(&clip.bone_tracks).enumerate() {
                if clip.excluded_bones.get(index) != Some(&true) {
                    bone.follow(track, rest, &layer);
                }
            }
            let moved = std::iter::zip(&mut sc.cur_controllers, &self.default_controllers);
            for ((controller, rest), track) in moved.zip(&clip.controller_tracks) {
                if !track.excluded {
                    controller.follow(&track.keyframes, rest, &layer);
                }
            }
        }

        for i in 0..bone_count {
            sc.local_mats[i] = compose_mat4_trs(&sc.cur_trs[i]);
        }
        let PuppetScratch {
            local_mats,
            world_pose,
            visit_state,
            ..
        } = &mut *sc;
        compute_world_matrices_into(&self.parents, local_mats, world_pose, visit_state);
        for limb in &self.limbs {
            self.bend_limb(limb, sc);
        }
        sc.cached_pose_time_bits = if has_overrides { None } else { Some(time_bits) };
    }

    /// Turns the bones of a limb so that the last one is on its target, as far as the limb reaches.
    fn bend_limb(&self, limb: &Limb, sc: &mut PuppetScratch) {
        let vector = |from: [f32; 2], to: [f32; 2]| [to[0] - from[0], to[1] - from[1]];
        let length = |v: [f32; 2]| v[0].hypot(v[1]);
        let angle = |v: [f32; 2]| v[1].atan2(v[0]);

        let [start, joint, end] = limb
            .bones
            .map(|bone| [sc.world_pose[bone][12], sc.world_pose[bone][13]]);
        let target = &sc.cur_controllers[limb.target];
        let goal = [target.pos[0], target.pos[1]];
        let line = vector(start, goal);
        let [upper, lower, distance] = [vector(start, joint), vector(joint, end), line].map(length);
        if upper.min(lower).min(distance) < 1e-3 {
            return;
        }

        // The start, the joint and the end make a triangle whose three sides are known.
        let reached = distance.clamp((upper - lower).abs(), upper + lower);
        let along = (upper * upper - lower * lower + reached * reached) / (2.0 * reached);
        let aside = (upper * upper - along * along).max(0.0).sqrt();
        let [x, y] = line.map(|v| v / distance);
        let side = limb.orientation.map_or(joint, |orientation| {
            let place = sc.cur_controllers[orientation].pos;
            [place[0], place[1]]
        });
        let side = vector(start, side);
        let aside = aside.copysign(x * side[1] - y * side[0]);
        let new_joint = [
            start[0] + x * along - y * aside,
            start[1] + y * along + x * aside,
        ];
        let new_end = [start[0] + x * reached, start[1] + y * reached];

        let mut end_angle = target.rot[2];
        if let Some(stretch) = limb.stretch {
            let pulled = ((distance - reached) / stretch).clamp(0.0, 1.0);
            let turn = angle(line) - end_angle;
            end_angle += turn.sin().atan2(turn.cos()) * pulled;
        }
        let end_axis = [
            sc.world_pose[limb.bones[2]][0],
            sc.world_pose[limb.bones[2]][1],
        ];
        let turns = [
            angle(vector(start, new_joint)) - angle(vector(start, joint)),
            angle(vector(new_joint, new_end)) - angle(vector(joint, end)),
            end_angle - angle(end_axis),
        ];
        let places = [start, new_joint, new_end];
        for ((bone, turn), place) in limb.bones.into_iter().zip(turns).zip(places) {
            let (sin, cos) = turn.sin_cos();
            let world = &mut sc.world_pose[bone];
            for column in 0..3 {
                let [x, y] = [world[column * 4], world[column * 4 + 1]];
                world[column * 4] = cos * x - sin * y;
                world[column * 4 + 1] = sin * x + cos * y;
            }
            [world[12], world[13]] = place;
            let world = *world;
            sc.local_mats[bone] = match usize::try_from(self.parents[bone]) {
                Ok(parent) => mul_mat4(&invert_mat4(&sc.world_pose[parent]), &world),
                Err(_) => world,
            };
        }
        // What hangs from the limb moves with it.
        let PuppetScratch {
            local_mats,
            world_pose,
            visit_state,
            ..
        } = sc;
        compute_world_matrices_into(&self.parents, local_mats, world_pose, visit_state);
    }

    /// Returns `true` if any loaded animation clip drives per-bone alpha (`MDLA0006` `bone_alpha_tracks`)
    /// with values differing from `1.0`.
    #[must_use]
    pub fn has_bone_alpha(&self) -> bool {
        *self.fades_bones.get_or_init(|| {
            self.animations.values().any(|a| {
                a.bone_alpha_tracks
                    .iter()
                    .any(|t| t.iter().any(|&v| (v - 1.0).abs() > 1e-3))
            })
        })
    }

    /// Weight of every morph target at `time_sec`, written to `out`. Stays empty without targets.
    pub fn evaluate_morph_weights(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
        out: &mut Vec<f32>,
    ) {
        out.clear();
        let Some(morphs) = &self.morphs else {
            return;
        };
        out.resize(morphs.targets.len(), 0.0);
        for layer in self.active_layers(time_sec, blend_overrides) {
            let ActiveLayer {
                clip,
                weight: blend,
                frame,
                ..
            } = layer;
            for track in clip.morph_tracks.iter().filter(|t| t.hash == morphs.hash) {
                let (Some(weight), Some(last)) = (
                    out.get_mut(usize::from(track.target)),
                    track.weights.len().checked_sub(1),
                ) else {
                    continue;
                };
                let idx0 = (frame.max(0.0) as usize).min(last);
                let idx1 = (idx0 + 1).min(last);
                let sample = track.weights[idx0]
                    + (track.weights[idx1] - track.weights[idx0]) * frame.fract().max(0.0);
                if layer.additive {
                    *weight += sample * blend;
                } else {
                    *weight += (sample - *weight) * blend;
                }
            }
        }
    }

    /// How far `weights` move the vertex that uses `slot` of the morph targets, in model units.
    #[must_use]
    pub fn morph_offset(&self, weights: &[f32], slot: u32) -> [f32; 3] {
        let mut sum = [0.0; 3];
        for (target, weight) in self.morphs.iter().flat_map(|m| &m.targets).zip(weights) {
            if let Some(offset) = target.offsets.get(slot as usize) {
                for (sum, offset) in sum.iter_mut().zip(offset) {
                    *sum += offset * weight;
                }
            }
        }
        sum
    }

    /// Evaluates per-bone alpha weights across active animation layers (`g_BonesAlpha[BONECOUNT]`),
    /// writing `bone_count` clamped `[0, 1]` floats into `out` (default `1.0`).
    pub fn evaluate_bone_alphas(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
        out: &mut Vec<f32>,
    ) {
        let bone_count = self.parents.len();
        out.clear();
        out.resize(bone_count, 1.0);
        if !self.has_bone_alpha() {
            return;
        }
        for layer in self.active_layers(time_sec, blend_overrides) {
            let ActiveLayer {
                clip,
                weight,
                frame,
                ..
            } = layer;
            let limit = bone_count.min(clip.bone_alpha_tracks.len());
            #[allow(clippy::needless_range_loop)]
            for bi in 0..limit {
                let track = &clip.bone_alpha_tracks[bi];
                if track.is_empty() {
                    continue;
                }
                let idx0 = (frame.floor().max(0.0) as usize).min(track.len() - 1);
                let idx1 = (idx0 + 1).min(track.len() - 1);
                let frac = (frame - frame.floor()).clamp(0.0, 1.0);
                let sample = (track[idx0] + (track[idx1] - track[idx0]) * frac).clamp(0.0, 1.0);
                if layer.additive {
                    // Additive layers only modulate bones whose alpha deviates from opaque 1.0.
                    out[bi] = (out[bi] + (sample - 1.0) * weight).clamp(0.0, 1.0);
                } else {
                    out[bi] = (out[bi] + (sample - out[bi]) * weight).clamp(0.0, 1.0);
                }
            }
        }
    }

    /// Original `animationlayers` JSON index for each animation layer in this rig.
    #[must_use]
    pub fn layer_source_indices(&self) -> Vec<usize> {
        self.layers.iter().map(|l| l.source_index).collect()
    }

    /// Evaluates active blend-channel curves (`MDLA extra_tracks`) across active animation layers
    /// for `puppettexturechannels` (`uniform vec4 g_BlendMap[BLENDROWCOUNT]`), writing
    /// `4 * ceil(channels / 4)` floats into `out`.
    pub fn evaluate_blend_weights(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
        out: &mut Vec<f32>,
    ) {
        let max_channels = self
            .animations
            .values()
            .map(|a| a.extra_tracks.len())
            .max()
            .unwrap_or(0);
        let padded = max_channels.max(1).div_ceil(4) * 4;
        out.clear();
        out.resize(padded, 0.0);

        for layer in self.active_layers(time_sec, blend_overrides) {
            let ActiveLayer {
                clip,
                weight,
                frame,
                ..
            } = layer;
            for (ch_idx, track) in clip.extra_tracks.iter().enumerate() {
                if track.is_empty() || ch_idx >= out.len() {
                    continue;
                }
                let idx0 = (frame.floor().max(0.0) as usize).min(track.len() - 1);
                let idx1 = (idx0 + 1).min(track.len() - 1);
                let frac = (frame - frame.floor()).clamp(0.0, 1.0);
                let sample = track[idx0] + (track[idx1] - track[idx0]) * frac;
                if layer.additive {
                    out[ch_idx] += sample * weight;
                } else {
                    out[ch_idx] = out[ch_idx] + (sample - out[ch_idx]) * weight;
                }
            }
        }
    }

    /// Evaluates all bone skinning matrices at `time_sec` and returns them packed as
    /// GLSL `std140` `mat4x3[BONECOUNT]` (`64 * bone_count` bytes).
    #[must_use]
    pub fn evaluate_bones_std140(&self, time_sec: f32) -> Vec<u8> {
        self.evaluate_bones_std140_with_overrides(time_sec, &[])
    }

    /// Evaluates all bone skinning matrices at `time_sec`, applying optional per-layer
    /// SceneScript blend overrides (`blend_overrides[layer_idx]`) into a reusable internal
    /// buffer and passing the slice to `f` (zero per-frame heap allocations).
    pub fn evaluate_bones_std140_into<F: FnOnce(&[u8])>(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
        f: F,
    ) {
        let bone_count = self.parents.len();
        let mut sc = self.scratch.borrow_mut();
        self.ensure_world_pose(&mut sc, time_sec, blend_overrides);

        let PuppetScratch {
            world_pose,
            out_bytes,
            ..
        } = &mut *sc;

        // Pack each bone's `skin = world_pose[i] * inv_bind_world[i]` into 64-byte std140 `mat4x3`.
        #[allow(clippy::needless_range_loop)]
        for i in 0..bone_count {
            let skin = mul_mat4(&world_pose[i], &self.inv_bind_world[i]);
            let base = i * 64;
            write_vec3_pad(&mut out_bytes[base..base + 16], [skin[0], skin[1], skin[2]]);
            write_vec3_pad(
                &mut out_bytes[base + 16..base + 32],
                [skin[4], skin[5], skin[6]],
            );
            write_vec3_pad(
                &mut out_bytes[base + 32..base + 48],
                [skin[8], skin[9], skin[10]],
            );
            write_vec3_pad(
                &mut out_bytes[base + 48..base + 64],
                [skin[12], skin[13], skin[14]],
            );
        }
        f(out_bytes);
    }

    /// Evaluates all bone skinning matrices at `time_sec`, applying optional per-layer
    /// SceneScript blend overrides (`blend_overrides[layer_idx]`).
    #[must_use]
    pub fn evaluate_bones_std140_with_overrides(
        &self,
        time_sec: f32,
        blend_overrides: &[Option<f32>],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        self.evaluate_bones_std140_into(time_sec, blend_overrides, |bytes| {
            out.extend_from_slice(bytes);
        });
        out
    }
}

/// The limbs of a skeleton that inverse kinematics moves. Only the depth that the editor gives to arms
/// and legs is known: a limb of any other moves as its clips say.
fn find_limbs(skeleton: &MdlSkeleton) -> Vec<Limb> {
    let parent = |bone: usize| {
        let parent = usize::try_from(skeleton.bones.get(bone)?.parent).ok()?;
        (parent < skeleton.bones.len()).then_some(parent)
    };
    let controllers = skeleton.controllers.iter().enumerate();
    controllers
        .filter(|(_, controller)| controller.kind == MdlControllerKind::Target)
        .filter_map(|(target, controller)| {
            let end = controller.bone as usize;
            let constraints = &skeleton.bones.get(end)?.constraints_json;
            let constraints: Value = serde_json::from_str(constraints).ok()?;
            if constraints["ik"] != true || constraints["ikd"] != 2 {
                return None;
            }
            let joint = parent(end)?;
            Some(Limb {
                bones: [parent(joint)?, joint, end],
                target,
                orientation: skeleton.controllers.iter().position(|other| {
                    other.bone == controller.bone && other.kind == MdlControllerKind::Orientation
                }),
                stretch: (constraints["ikr"] == true)
                    .then(|| constraints["ikrd"].as_f64().unwrap_or_default().max(1e-3) as f32),
            })
        })
        .collect()
}

fn write_vec3_pad(dst: &mut [u8], v: [f32; 3]) {
    dst[0..4].copy_from_slice(&v[0].to_le_bytes());
    dst[4..8].copy_from_slice(&v[1].to_le_bytes());
    dst[8..12].copy_from_slice(&v[2].to_le_bytes());
    dst[12..16].copy_from_slice(&0.0f32.to_le_bytes());
}

fn wrap_frame(raw: f32, length: f32, mode: MdlAnimationMode) -> f32 {
    if length <= 0.0 || !raw.is_finite() {
        return 0.0;
    }
    match mode {
        MdlAnimationMode::Loop => raw.rem_euclid(length),
        MdlAnimationMode::Mirror => {
            let period = length * 2.0;
            let m = raw.rem_euclid(period);
            if m <= length { m } else { period - m }
        }
        MdlAnimationMode::Single => raw.clamp(0.0, length),
    }
}

fn sample_track(track: &[MdlBoneKeyframe], frame: f32) -> Option<MdlBoneKeyframe> {
    if track.is_empty() {
        return None;
    }
    let last = track.len() - 1;
    if last == 0 || frame <= 0.0 {
        return Some(track[0]);
    }
    let f = frame.clamp(0.0, last as f32);
    let i0 = (f.floor() as usize).min(last);
    let i1 = (i0 + 1).min(last);
    let t = (f - i0 as f32).clamp(0.0, 1.0);
    let a = track[i0];
    let b = track[i1];
    Some(MdlBoneKeyframe {
        position: [
            a.position[0] + (b.position[0] - a.position[0]) * t,
            a.position[1] + (b.position[1] - a.position[1]) * t,
            a.position[2] + (b.position[2] - a.position[2]) * t,
        ],
        rotation: [
            a.rotation[0] + (b.rotation[0] - a.rotation[0]) * t,
            a.rotation[1] + (b.rotation[1] - a.rotation[1]) * t,
            a.rotation[2] + (b.rotation[2] - a.rotation[2]) * t,
        ],
        scale: [
            a.scale[0] + (b.scale[0] - a.scale[0]) * t,
            a.scale[1] + (b.scale[1] - a.scale[1]) * t,
            a.scale[2] + (b.scale[2] - a.scale[2]) * t,
        ],
    })
}

fn parse_blend_curve(val: &Value, user_props: &BTreeMap<String, Value>) -> BlendCurve {
    if let Some(f) = val.as_f64() {
        return BlendCurve::Constant(f as f32);
    }
    if let Some(obj) = val.as_object() {
        if let Some(anim) = obj.get("animation").and_then(Value::as_object)
            && let Some(c0) = anim.get("c0").and_then(Value::as_array)
        {
            let opts = anim.get("options").and_then(Value::as_object);
            let fps = opts
                .and_then(|o| o.get("fps"))
                .and_then(Value::as_f64)
                .unwrap_or(30.0) as f32;
            let length = opts
                .and_then(|o| o.get("length"))
                .and_then(Value::as_f64)
                .unwrap_or(60.0) as f32;
            let mode = match opts
                .and_then(|o| o.get("mode"))
                .and_then(Value::as_str)
                .unwrap_or("loop")
                .to_ascii_lowercase()
                .as_str()
            {
                "mirror" => MdlAnimationMode::Mirror,
                "single" => MdlAnimationMode::Single,
                _ => MdlAnimationMode::Loop,
            };
            let mut keys: Vec<(f32, f32)> = c0
                .iter()
                .filter_map(|k| {
                    let f = k.get("frame")?.as_f64()? as f32;
                    let v = k.get("value")?.as_f64()? as f32;
                    Some((f, v))
                })
                .collect();
            keys.sort_by(|a, b| a.0.total_cmp(&b.0));
            if !keys.is_empty() {
                return BlendCurve::Timeline {
                    fps,
                    length,
                    mode,
                    keys,
                };
            }
        }
        return BlendCurve::Constant(resolve_f32_val(val, user_props, 1.0));
    }
    BlendCurve::Constant(1.0)
}

fn resolve_f32_val(val: &Value, user_props: &BTreeMap<String, Value>, default: f32) -> f32 {
    if let Some(f) = val.as_f64() {
        return f as f32;
    }
    if let Some(obj) = val.as_object() {
        if let Some(user_name) = obj.get("user").and_then(Value::as_str)
            && let Some(pv) = user_props.get(user_name)
            && let Some(f) = pv.as_f64()
        {
            return f as f32;
        }
        if let Some(v) = obj.get("value").and_then(Value::as_f64) {
            return v as f32;
        }
    }
    default
}

fn resolve_bool_val(val: &Value, user_props: &BTreeMap<String, Value>, default: bool) -> bool {
    if let Some(b) = val.as_bool() {
        return b;
    }
    if let Some(obj) = val.as_object() {
        if let Some(user_name) = obj.get("user").and_then(Value::as_str)
            && let Some(pv) = user_props.get(user_name)
            && let Some(b) = pv.as_bool()
        {
            return b;
        }
        if let Some(b) = obj.get("value").and_then(Value::as_bool) {
            return b;
        }
    }
    default
}

/// Composes a column-major 4×4 matrix `T(pos) * Rz(rot.z) * Ry(rot.y) * Rx(rot.x) * S(scale)`.
#[must_use]
pub fn compose_mat4_trs(trs: &BoneTrs) -> [f32; 16] {
    let (sx, cx) = trs.rot[0].sin_cos();
    let (sy, cy) = trs.rot[1].sin_cos();
    let (sz, cz) = trs.rot[2].sin_cos();

    let r00 = cy * cz;
    let r10 = cy * sz;
    let r20 = -sy;

    let r01 = cz * sy * sx - sz * cx;
    let r11 = sz * sy * sx + cz * cx;
    let r21 = cy * sx;

    let r02 = cz * sy * cx + sz * sx;
    let r12 = sz * sy * cx - cz * sx;
    let r22 = cy * cx;

    [
        r00 * trs.scale[0],
        r10 * trs.scale[0],
        r20 * trs.scale[0],
        0.0,
        r01 * trs.scale[1],
        r11 * trs.scale[1],
        r21 * trs.scale[1],
        0.0,
        r02 * trs.scale[2],
        r12 * trs.scale[2],
        r22 * trs.scale[2],
        0.0,
        trs.pos[0],
        trs.pos[1],
        trs.pos[2],
        1.0,
    ]
}

/// Decomposes a column-major 4×4 affine matrix into [`BoneTrs`] (`T * Rz * Ry * Rx * S`).
#[must_use]
pub fn decompose_mat4_trs(m: &[f32; 16]) -> BoneTrs {
    let pos = [m[12], m[13], m[14]];
    let mut sx = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
    let mut sy = (m[4] * m[4] + m[5] * m[5] + m[6] * m[6]).sqrt();
    let mut sz = (m[8] * m[8] + m[9] * m[9] + m[10] * m[10]).sqrt();

    // Detect reflection via upper-3x3 determinant and absorb sign into `sx`.
    let det3 = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9])
        + m[8] * (m[1] * m[6] - m[2] * m[5]);
    if det3 < 0.0 {
        sx = -sx;
    }

    let inv_sx = if sx.abs() > 1e-6 { 1.0 / sx } else { 0.0 };
    let inv_sy = if sy.abs() > 1e-6 { 1.0 / sy } else { 0.0 };
    let inv_sz = if sz.abs() > 1e-6 { 1.0 / sz } else { 0.0 };
    if sx.abs() <= 1e-6 {
        sx = 1.0;
    }
    if sy.abs() <= 1e-6 {
        sy = 1.0;
    }
    if sz.abs() <= 1e-6 {
        sz = 1.0;
    }

    let r00 = m[0] * inv_sx;
    let r10 = m[1] * inv_sx;
    let r20 = m[2] * inv_sx;
    let r11 = m[5] * inv_sy;
    let r21 = m[6] * inv_sy;
    let r12 = m[9] * inv_sz;
    let r22 = m[10] * inv_sz;

    let ry = (-r20).clamp(-1.0, 1.0).asin();
    let (rx, rz) = if ry.cos().abs() > 1e-5 {
        (r21.atan2(r22), r10.atan2(r00))
    } else {
        ((-r12).atan2(r11), 0.0)
    };

    BoneTrs {
        pos,
        rot: [rx, ry, rz],
        scale: [sx, sy, sz],
    }
}

fn compute_world_matrices(parents: &[i32], locals: &[[f32; 16]]) -> Vec<[f32; 16]> {
    let n = locals.len();
    let mut world = vec![identity_mat4(); n];
    let mut state = vec![0u8; n];
    compute_world_matrices_into(parents, locals, &mut world, &mut state);
    world
}

fn compute_world_matrices_into(
    parents: &[i32],
    locals: &[[f32; 16]],
    world: &mut [[f32; 16]],
    state: &mut [u8],
) {
    let n = locals.len();
    state.fill(0);

    fn resolve(
        idx: usize,
        parents: &[i32],
        locals: &[[f32; 16]],
        world: &mut [[f32; 16]],
        state: &mut [u8],
    ) -> [f32; 16] {
        if state[idx] == 2 {
            return world[idx];
        }
        if state[idx] == 1 {
            // Cycle guard.
            return locals[idx];
        }
        state[idx] = 1;
        let p = parents[idx];
        let mat = if p >= 0 && (p as usize) < locals.len() && (p as usize) != idx {
            let pm = resolve(p as usize, parents, locals, world, state);
            mul_mat4(&pm, &locals[idx])
        } else {
            locals[idx]
        };
        world[idx] = mat;
        state[idx] = 2;
        mat
    }

    for i in 0..n {
        let _ = resolve(i, parents, locals, world, state);
    }
}

const fn identity_mat4() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, //
    ]
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}

/// Column-major 4×4 matrix inverse via Gauss-Jordan elimination with partial pivoting.
pub(crate) fn invert_mat4(m: &[f32; 16]) -> [f32; 16] {
    let mut aug = [[0.0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            aug[r][c] = f64::from(m[c * 4 + r]);
        }
        aug[r][4 + r] = 1.0;
    }

    for i in 0..4 {
        // Partial pivot for numerical stability.
        let mut pivot_row = i;
        let mut max_val = aug[i][i].abs();
        for (r, row) in aug.iter().enumerate().skip(i + 1) {
            if row[i].abs() > max_val {
                max_val = row[i].abs();
                pivot_row = r;
            }
        }
        if max_val < 1e-12 {
            return identity_mat4();
        }
        if pivot_row != i {
            aug.swap(i, pivot_row);
        }
        let piv = aug[i][i];
        for val in &mut aug[i] {
            *val /= piv;
        }
        for r in 0..4 {
            if r != i {
                let factor = aug[r][i];
                #[allow(clippy::needless_range_loop)]
                for c in 0..8 {
                    aug[r][c] -= factor * aug[i][c];
                }
            }
        }
    }

    let mut out = [0.0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = aug[r][4 + c] as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use frame_pkg::{MdlBone, MdlController, MdlControllerTrack, MdlMorphTarget, MdlMorphTrack};

    use super::*;

    #[test]
    fn trs_compose_decompose_and_invert_round_trip() {
        let trs = BoneTrs {
            pos: [120.5, -44.25, 3.0],
            rot: [0.15, -0.22, 0.37],
            scale: [1.25, 0.85, 1.0],
        };
        let mat = compose_mat4_trs(&trs);
        let back = decompose_mat4_trs(&mat);
        for k in 0..3 {
            assert!((trs.pos[k] - back.pos[k]).abs() < 1e-4);
            assert!((trs.rot[k] - back.rot[k]).abs() < 1e-4);
            assert!((trs.scale[k] - back.scale[k]).abs() < 1e-4);
        }

        let inv = invert_mat4(&mat);
        let prod = mul_mat4(&mat, &inv);
        let id = identity_mat4();
        for i in 0..16 {
            assert!((prod[i] - id[i]).abs() < 1e-4);
        }
    }

    #[test]
    fn evaluate_blend_weights_samples_extra_tracks_with_interpolation() {
        let mut anims = HashMap::new();
        anims.insert(
            100,
            MdlAnimation {
                id: 100,
                name: "Blink".to_string(),
                mode: MdlAnimationMode::Loop,
                fps: 10.0,
                frame_count: 2,
                bone_tracks: Vec::new(),
                excluded_bones: Vec::new(),
                controller_tracks: Vec::new(),
                extra_tracks: vec![vec![1.0, 0.5, 0.0]],
                bone_alpha_tracks: Vec::new(),
                morph_tracks: Vec::new(),
            },
        );
        let rig = PuppetRig {
            names: Vec::new(),
            parents: vec![-1],
            inv_bind_world: vec![identity_mat4()],
            default_local_trs: vec![BoneTrs::default()],
            limbs: Vec::new(),
            default_controllers: Vec::new(),
            attachments: Vec::new(),
            animations: anims,
            layers: vec![PuppetAnimLayer {
                source_index: 0,
                name: String::new(),
                animation_id: 100,
                additive: false,
                visible: true,
                rate: 1.0,
                blend: BlendCurve::Constant(1.0),
            }],
            scratch: RefCell::new(PuppetScratch {
                cur_trs: vec![BoneTrs::default()],
                cur_controllers: Vec::new(),
                local_mats: vec![identity_mat4()],
                world_pose: vec![identity_mat4()],
                visit_state: vec![0],
                out_bytes: vec![0; 64],
                cached_pose_time_bits: None,
            }),
            layer_times: RefCell::default(),
            scripted: RefCell::default(),
            morphs: None,
            fades_bones: OnceCell::new(),
        };

        let mut weights = Vec::new();
        rig.evaluate_blend_weights(0.0, &[], &mut weights);
        assert_eq!(weights.len(), 4);
        assert!((weights[0] - 1.0).abs() < 1e-5);

        rig.evaluate_blend_weights(0.05, &[], &mut weights);
        assert!((weights[0] - 0.75).abs() < 1e-5);

        rig.evaluate_blend_weights(0.1, &[Some(0.5)], &mut weights);
        assert!((weights[0] - 0.25).abs() < 1e-5);
    }

    #[test]
    fn evaluate_bone_alphas_interpolates_mdla0006_tracks() {
        let mut anims = HashMap::new();
        anims.insert(
            200,
            MdlAnimation {
                id: 200,
                name: "EyeFade".to_string(),
                mode: MdlAnimationMode::Loop,
                fps: 10.0,
                frame_count: 2,
                bone_tracks: Vec::new(),
                excluded_bones: Vec::new(),
                controller_tracks: Vec::new(),
                extra_tracks: Vec::new(),
                bone_alpha_tracks: vec![vec![1.0, 0.6, 0.2]],
                morph_tracks: Vec::new(),
            },
        );
        let rig = PuppetRig {
            names: Vec::new(),
            parents: vec![-1],
            inv_bind_world: vec![identity_mat4()],
            default_local_trs: vec![BoneTrs::default()],
            limbs: Vec::new(),
            default_controllers: Vec::new(),
            attachments: Vec::new(),
            animations: anims,
            layers: vec![PuppetAnimLayer {
                source_index: 0,
                name: String::new(),
                animation_id: 200,
                additive: false,
                visible: true,
                rate: 1.0,
                blend: BlendCurve::Constant(1.0),
            }],
            scratch: RefCell::new(PuppetScratch {
                cur_trs: vec![BoneTrs::default()],
                cur_controllers: Vec::new(),
                local_mats: vec![identity_mat4()],
                world_pose: vec![identity_mat4()],
                visit_state: vec![0],
                out_bytes: vec![0; 64],
                cached_pose_time_bits: None,
            }),
            layer_times: RefCell::default(),
            scripted: RefCell::default(),
            morphs: None,
            fades_bones: OnceCell::new(),
        };
        assert!(rig.has_bone_alpha());
        let mut alphas = Vec::new();
        rig.evaluate_bone_alphas(0.05, &[], &mut alphas);
        assert_eq!(alphas.len(), 1);
        assert!((alphas[0] - 0.8).abs() < 1e-5);

        // A scripted speed keeps its own clock, whatever the scene time is.
        rig.set_layer_time(0, 0.1);
        rig.evaluate_bone_alphas(7.3, &[], &mut alphas);
        assert!((alphas[0] - 0.6).abs() < 1e-5);
    }

    /// A puppet with a single bone.
    fn one_bone<const N: usize>(
        clips: [MdlAnimation; N],
        layers: Vec<PuppetAnimLayer>,
    ) -> PuppetRig {
        PuppetRig {
            names: Vec::new(),
            parents: vec![-1],
            inv_bind_world: vec![identity_mat4()],
            default_local_trs: vec![BoneTrs::default()],
            limbs: Vec::new(),
            default_controllers: Vec::new(),
            attachments: Vec::new(),
            animations: clips.map(|clip| (clip.id, clip)).into(),
            layers,
            scratch: RefCell::new(PuppetScratch {
                cur_trs: vec![BoneTrs::default()],
                cur_controllers: Vec::new(),
                local_mats: vec![identity_mat4()],
                world_pose: vec![identity_mat4()],
                visit_state: vec![0],
                out_bytes: vec![0; 64],
                cached_pose_time_bits: None,
            }),
            layer_times: RefCell::default(),
            scripted: RefCell::default(),
            morphs: None,
            fades_bones: OnceCell::new(),
        }
    }

    #[test]
    fn a_clip_moves_only_its_own_bones() {
        let at = |x: f32| MdlBoneKeyframe {
            position: [x, 0.0, 0.0],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        };
        // The second clip holds the bone at rest, but leaves it to the first one.
        let clip = |id, x, excluded| MdlAnimation {
            id,
            name: String::new(),
            mode: MdlAnimationMode::Loop,
            fps: 1.0,
            frame_count: 1,
            bone_tracks: vec![vec![at(x); 2]],
            excluded_bones: vec![excluded],
            controller_tracks: Vec::new(),
            extra_tracks: Vec::new(),
            bone_alpha_tracks: Vec::new(),
            morph_tracks: Vec::new(),
        };
        let layer = |animation_id| PuppetAnimLayer {
            source_index: 0,
            name: String::new(),
            animation_id,
            additive: false,
            visible: true,
            rate: 1.0,
            blend: BlendCurve::Constant(1.0),
        };
        let place = |excluded| {
            let clips = [clip(1, 20.0, false), clip(2, 0.0, excluded)];
            let rig = one_bone(clips, vec![layer(1), layer(2)]);
            rig.bone_transforms(0.0, &[])[0][12]
        };
        assert_eq!(place(true), 20.0);
        assert_eq!(place(false), 0.0);
    }

    /// A leg that hangs from a hip at `hip`, which is at the origin while the leg rests: the knee is at
    /// `(-3, -4)` and the foot at `(0, -8)`, where its target is. Returns where the three are, and the
    /// angle of the foot.
    fn bent_leg(hip: [f32; 2], target: [f32; 2], bends_to: f32) -> ([[f32; 2]; 3], f32) {
        let bone = |parent, x: f32, y: f32, constraints: &str| {
            let mut bind_local_matrix = identity_mat4();
            [bind_local_matrix[12], bind_local_matrix[13]] = [x, y];
            MdlBone {
                name: String::new(),
                flags: 1,
                parent,
                bind_local_matrix,
                constraints_json: constraints.to_string(),
            }
        };
        let controller = |kind| MdlController {
            bone: 3,
            kind,
            bind_matrix: identity_mat4(),
        };
        let at = |[x, y]: [f32; 2]| {
            vec![MdlBoneKeyframe {
                position: [x, y, 0.0],
                rotation: [0.0; 3],
                scale: [1.0; 3],
            }]
        };
        let track = |place| MdlControllerTrack {
            excluded: false,
            keyframes: at(place),
        };
        let ik = r#"{"ik":true,"ikd":2,"ikr":true,"ikrd":2}"#;
        let mdl = MdlFile {
            mdlv_version: 19,
            model_flags: 0,
            submeshes: Vec::new(),
            skeleton: Some(MdlSkeleton {
                mdls_version: 2,
                bones: vec![
                    bone(-1, 0.0, 0.0, ""),
                    bone(0, 0.0, 0.0, ""),
                    bone(1, -3.0, -4.0, ""),
                    bone(2, 3.0, -4.0, ik),
                ],
                default_local_poses: None,
                controllers: vec![
                    controller(MdlControllerKind::Orientation),
                    controller(MdlControllerKind::Target),
                ],
            }),
            attachments: Vec::new(),
            animations: vec![MdlAnimation {
                id: 7,
                name: String::new(),
                mode: MdlAnimationMode::Loop,
                fps: 1.0,
                frame_count: 0,
                bone_tracks: vec![at(hip), at([0.0, 0.0]), at([-3.0, -4.0]), at([3.0, -4.0])],
                excluded_bones: vec![false, true, true, true],
                controller_tracks: vec![track([bends_to, -4.0]), track(target)],
                extra_tracks: Vec::new(),
                bone_alpha_tracks: Vec::new(),
                morph_tracks: Vec::new(),
            }],
            morphs: None,
        };
        let layers = [serde_json::json!({ "animation": 7 })];
        let rig = PuppetRig::from_mdl(&mdl, &layers, &BTreeMap::new()).expect("a rig");
        let bones = compute_world_matrices(&rig.parents, &rig.bone_transforms(0.0, &[]));
        let foot = bones[3][1].atan2(bones[3][0]);
        ([1, 2, 3].map(|b| [bones[b][12], bones[b][13]]), foot)
    }

    #[test]
    fn a_foot_stays_on_its_target_while_the_hip_moves() {
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-3;
        let length = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);

        let ([_, knee, foot], _) = bent_leg([0.0, 0.0], [0.0, -8.0], -10.0);
        assert!(close(knee, [-3.0, -4.0]) && close(foot, [0.0, -8.0]));
        // The hip goes down 2: the knee sticks out more, and the bones keep their lengths.
        let ([hip, knee, foot], angle) = bent_leg([0.0, -2.0], [0.0, -8.0], -10.0);
        assert!(close(hip, [0.0, -2.0]) && close(foot, [0.0, -8.0]));
        assert!(close(knee, [-4.0, -5.0]), "{knee:?}");
        assert!((length(hip, knee) - 5.0).abs() < 1e-3 && (length(knee, foot) - 5.0).abs() < 1e-3);
        assert!(angle.abs() < 1e-4, "the foot stays flat: {angle}");
        // The knee goes to the side of the other controller.
        let ([_, knee, _], _) = bent_leg([0.0, -2.0], [0.0, -8.0], 10.0);
        assert!(close(knee, [4.0, -5.0]), "{knee:?}");
        // Out of reach: the leg is straight, and the foot points at the target.
        let ([_, knee, foot], angle) = bent_leg([0.0, 0.0], [0.0, -20.0], -10.0);
        assert!(close(knee, [0.0, -5.0]) && close(foot, [0.0, -10.0]));
        assert!(
            (angle + std::f32::consts::FRAC_PI_2).abs() < 1e-4,
            "{angle}"
        );
    }

    #[test]
    fn scripts_decide_which_clips_move_a_puppet() {
        // The bone goes 10 units to the right in a second.
        let clip = |id, name: &str, mode| MdlAnimation {
            id,
            name: name.to_string(),
            mode,
            fps: 10.0,
            frame_count: 10,
            bone_tracks: vec![
                (0..=10u8)
                    .map(|frame| MdlBoneKeyframe {
                        position: [f32::from(frame), 0.0, 0.0],
                        rotation: [0.0; 3],
                        scale: [1.0; 3],
                    })
                    .collect(),
            ],
            excluded_bones: Vec::new(),
            controller_tracks: Vec::new(),
            extra_tracks: Vec::new(),
            bone_alpha_tracks: Vec::new(),
            morph_tracks: Vec::new(),
        };
        let clips = [
            clip(1, "Sway", MdlAnimationMode::Loop),
            clip(2, "Turn", MdlAnimationMode::Loop),
        ];
        let hidden = PuppetAnimLayer {
            source_index: 3,
            name: "Idle".to_string(),
            animation_id: 1,
            additive: false,
            visible: false,
            rate: 1.0,
            blend: BlendCurve::Constant(1.0),
        };
        let rig = one_bone(clips, vec![hidden]);
        let bone_x = |time| {
            let bones = rig.evaluate_bones_std140(time);
            f32::from_le_bytes(bones[48..52].try_into().unwrap())
        };
        assert_eq!(bone_x(0.5), 0.0);
        let described = rig.describe("Fox");
        assert_eq!(described.clips.len(), 2);
        assert!(!described.animations[0].visible && described.animations[0].source == 3);

        let shown = ScriptAnimation {
            source: Some(3),
            clip: 1,
            additive: false,
            controlled: true,
            visible: true,
            blend: None,
            frame: 2.0,
            speed: 10.0,
            since: 1.0,
            once: false,
            fades: [0.0; 2],
        };
        // Added by a script: it stops at the end, although its clip repeats.
        let added = ScriptAnimation {
            source: None,
            clip: 2,
            blend: Some(1.0),
            frame: 0.0,
            once: true,
            fades: [0.5; 2],
            ..shown.clone()
        };
        rig.set_animations(vec![shown.clone()]);
        assert_eq!([1.5, 2.0].map(bone_x), [7.0, 2.0]);
        rig.set_animations(vec![shown, added]);
        assert_eq!(
            rig.active_clips(1.25),
            [("Sway", 4.5, 1.0), ("Turn", 2.5, 0.5)]
        );
        assert_eq!(bone_x(1.25), 3.5);
        assert_eq!(rig.active_clips(1.5)[1], ("Turn", 5.0, 1.0));
        assert_eq!(rig.active_clips(2.5).len(), 1);
    }

    #[test]
    fn morph_weights_add_up_over_the_layers_and_move_the_vertex() {
        let track = |target, weights: &[f32]| MdlMorphTrack {
            hash: 9,
            target,
            weights: weights.to_vec(),
        };
        let clip = |id, morph_tracks| MdlAnimation {
            id,
            name: String::new(),
            mode: MdlAnimationMode::Loop,
            fps: 10.0,
            frame_count: 2,
            bone_tracks: Vec::new(),
            excluded_bones: Vec::new(),
            controller_tracks: Vec::new(),
            extra_tracks: Vec::new(),
            bone_alpha_tracks: Vec::new(),
            morph_tracks,
        };
        let layer = |source_index, animation_id, additive| PuppetAnimLayer {
            source_index,
            name: String::new(),
            animation_id,
            additive,
            visible: true,
            rate: 1.0,
            blend: BlendCurve::Constant(1.0),
        };
        let target = |offset| MdlMorphTarget {
            name: String::new(),
            offsets: vec![[0.0; 3], offset],
        };
        let clips = [
            clip(1, vec![track(0, &[0.0, 1.0, 0.0])]),
            clip(2, vec![track(0, &[0.2; 3]), track(1, &[1.0; 3])]),
        ];
        let rig = PuppetRig {
            morphs: Some(MdlMorphs {
                hash: 9,
                targets: vec![target([10.0, 0.0, 0.0]), target([0.0, 4.0, 0.0])],
            }),
            ..one_bone(clips, vec![layer(0, 1, false), layer(1, 2, true)])
        };
        let mut weights = Vec::new();
        rig.evaluate_morph_weights(0.05, &[None, Some(0.5)], &mut weights);
        assert!((weights[0] - 0.6).abs() < 1e-5 && (weights[1] - 0.5).abs() < 1e-5);
        assert_eq!(rig.morph_offset(&weights, 0), [0.0; 3]);
        let moved = rig.morph_offset(&weights, 1);
        assert!((moved[0] - 6.0).abs() < 1e-4 && (moved[1] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn evaluate_attachment_combines_animated_bone_chain_and_local_offset() {
        let mut anims = HashMap::new();
        anims.insert(
            300,
            MdlAnimation {
                id: 300,
                name: "Nod".to_string(),
                mode: MdlAnimationMode::Single,
                fps: 10.0,
                frame_count: 1,
                bone_tracks: vec![
                    vec![
                        MdlBoneKeyframe {
                            position: [0.0, 100.0, 0.0],
                            rotation: [0.0; 3],
                            scale: [1.0; 3],
                        },
                        MdlBoneKeyframe {
                            position: [10.0, 120.0, 0.0],
                            rotation: [0.0; 3],
                            scale: [1.0; 3],
                        },
                    ],
                    vec![
                        MdlBoneKeyframe {
                            position: [5.0, 150.0, 0.0],
                            rotation: [0.0; 3],
                            scale: [1.0; 3],
                        },
                        MdlBoneKeyframe {
                            position: [5.0, 150.0, 0.0],
                            rotation: [0.0; 3],
                            scale: [1.0; 3],
                        },
                    ],
                ],
                excluded_bones: Vec::new(),
                controller_tracks: Vec::new(),
                extra_tracks: Vec::new(),
                bone_alpha_tracks: Vec::new(),
                morph_tracks: Vec::new(),
            },
        );
        let mut att_mat = identity_mat4();
        att_mat[12] = -30.0;
        att_mat[13] = 115.0;
        let rig = PuppetRig {
            names: Vec::new(),
            parents: vec![-1, 0],
            inv_bind_world: vec![identity_mat4(); 2],
            default_local_trs: vec![
                BoneTrs {
                    pos: [0.0, 100.0, 0.0],
                    ..BoneTrs::default()
                },
                BoneTrs {
                    pos: [5.0, 150.0, 0.0],
                    ..BoneTrs::default()
                },
            ],
            limbs: Vec::new(),
            default_controllers: Vec::new(),
            attachments: vec![MdlAttachment {
                bone_index: 1,
                name: "head".to_string(),
                local_matrix: att_mat,
            }],
            animations: anims,
            layers: vec![PuppetAnimLayer {
                source_index: 0,
                name: String::new(),
                animation_id: 300,
                additive: false,
                visible: true,
                rate: 1.0,
                blend: BlendCurve::Constant(1.0),
            }],
            scratch: RefCell::new(PuppetScratch {
                cur_trs: vec![BoneTrs::default(); 2],
                cur_controllers: Vec::new(),
                local_mats: vec![identity_mat4(); 2],
                world_pose: vec![identity_mat4(); 2],
                visit_state: vec![0; 2],
                out_bytes: vec![0; 128],
                cached_pose_time_bits: None,
            }),
            layer_times: RefCell::default(),
            scripted: RefCell::default(),
            morphs: None,
            fades_bones: OnceCell::new(),
        };

        let m0 = rig
            .evaluate_attachment_mat4("head", 0.0, &[])
            .expect("head attachment at t=0");
        assert!((m0[12] - (-25.0)).abs() < 1e-4);
        assert!((m0[13] - 365.0).abs() < 1e-4);

        let m1 = rig
            .evaluate_attachment_mat4("head", 0.1, &[])
            .expect("head attachment at t=0.1");
        assert!((m1[12] - (-15.0)).abs() < 1e-4);
        assert!((m1[13] - 385.0).abs() < 1e-4);
    }
}
