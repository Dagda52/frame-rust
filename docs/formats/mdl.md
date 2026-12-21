# Wallpaper Engine `.mdl` Model & Puppet Binary Format Specification

> **Clean-room specification**: Authored from empirical binary inspection of user-installed Wallpaper Engine assets (`MDLV0004`, `MDLV0014`, `MDLV0017`, `MDLV0019`, `MDLV0023`, `MDLV0026`, `MDLS0002`, `MDLA0005`) and public shader declarations (`generic4.vert`, `genericimage4.vert`, `puppettexturechannels.vert`). No code from GPL-licensed projects was copied or translated.

## 1. Overview

Wallpaper Engine stores both 2D skinned puppet warp meshes (referenced via `"puppet": "models/..._puppet.mdl"` in a model JSON) and 3D static/rigged meshes in its proprietary little-endian binary `.mdl` format.

A `.mdl` file is a sequence of tagged sections, each starting with a 9-byte null-terminated ASCII magic string (`MDL<kind><4-digit version>\0`):

| Section Magic | Purpose | Presence |
|---|---|---|
| `MDLV####` | Mesh header, submeshes, vertex buffers, index buffers | Required (always at byte offset 0) |
| `MDLS####` | Skeleton hierarchy, bind-pose matrices, default assembled pose, bone metadata | Optional (present on rigged puppets) |
| `MDAT####` | Named bone attachment points (bone index + local `4×4` transform) | Optional (present on puppets with child attachments) |
| `MDLA####` | Skeletal animation clips (per-bone TRS keyframe tracks + extra float tracks) | Optional (present on animated puppets) |

Files terminate with a trailing `0x00` byte after the final section's end offset.

---

## 2. `MDLV####` — Mesh & Submesh Section

Observed versions: `MDLV0004` / `MDLV0014` (legacy 3D meshes), `MDLV0017` (stock editor meshes), `MDLV0019` (2D puppets with skinning and channelmap submeshes), `MDLV0023` / `MDLV0026` (modern multi-submesh 3D meshes).

### 2.1 File Header
All multi-byte integers and floats are little-endian (`u32`, `i32`, `u16`, `f32`):

| Offset | Type | Field | Notes |
|---|---|---|---|
| `0` | `[u8; 9]` | `magic` | `"MDLV0004\0"`, `"MDLV0014\0"`, `"MDLV0017\0"`, `"MDLV0019\0"`, `"MDLV0023\0"`, `"MDLV0026\0"` |
| `9` | `u32` | `model_flags` | Feature/attribute bitmask summary for the model (e.g. `0x0180_0009` for skinned puppet, `0x0000_000f` / `0x0000_000b` / `0x0000_0009` / `0x0000_0027` for static 3D meshes). Also serves as the submesh `vertex_flags` on `MDLV < 17`. |
| `13` | `u32` | `material_count` | Number of null-terminated material paths stored per submesh (typically `1`; observed as `2` on alternate-skin meshes such as `audiophile/grid.mdl`) |
| `17` | `u32` | `submesh_count` | Number of submeshes stored consecutively |

### 2.2 Submesh Records (`submesh_count` times)

Each submesh record consists of:

1. `material_paths`: `max(material_count, 1)` null-terminated UTF-8 paths (index `0` is the primary material, e.g. `"materials/models/little head/kitty head 10 bit.json"`).
2. `submesh_kind: u32`:
   - `0`: Standard renderable mesh submesh (no extra header word).
   - `2`: Channelmap / blend-overlay auxiliary submesh (observed in `MDLV0019` with `puppettexturechannels` shader); followed immediately by one extra `u32` (`blend_channel_count`, observed as `1`).
3. **Version-dependent bounds & vertex format**:
   - In `MDLV >= 17` (`MDLV0017`, `MDLV0019`, `MDLV0023`, `MDLV0026`):
     - `aabb_min: [f32; 3]`, `aabb_max: [f32; 3]` (24 bytes; all zeroes on 2D puppets, world/local bounds on 3D meshes).
     - `vertex_flags: u32`: Per-submesh interleaved vertex attribute bitmask.
   - In `MDLV < 17` (`MDLV0004`, `MDLV0014`):
     - No `aabb_min`/`aabb_max` and no per-submesh `vertex_flags`; `vertex_flags` inherits `model_flags` from the file header.
4. `vertex_bytes_len: u32`: Total byte size of the interleaved vertex buffer (`vertex_count * stride`).
5. `vertex_data: [u8; vertex_bytes_len]`: Interleaved vertex records.
6. `index_bytes_len: u32`: Total byte size of the triangle index buffer (`index_count * 2`, little-endian `u16` triangle list).
7. `index_data: [u8; index_bytes_len]`: Little-endian `u16` indices (`index_bytes_len / 2` entries, grouped in triplets).
8. **Version-dependent submesh trailer**:
   - In `MDLV >= 23` (`MDLV0023`, `MDLV0026`), each submesh is followed by a 6-byte trailer (`00 00 00 00 00 00`) before the next submesh or trailing EOF/metadata bytes.
   - In `MDLV < 23` (`MDLV0004`, `MDLV0014`, `MDLV0017`, `MDLV0019`), no per-submesh trailer is present (submesh `i + 1` or `MDLS####` begins immediately after `index_data`).

### 2.3 Vertex Attribute Bitmask & Interleaved Layout (`vertex_flags`)

Attributes appear in each vertex record in the following fixed order when their corresponding bit is set in `vertex_flags`:

| Order | Bit | Attribute Name (WE Shader) | Type | Size (bytes) |
|---|---|---|---|---|
| 1 | `0x0000_0001` | `a_Position` | `[f32; 3]` | 12 |
| 2 | `0x0000_0002` | `a_Normal` | `[f32; 3]` | 12 |
| 3 | `0x0000_0004` | `a_Tangent4` | `[f32; 4]` | 16 |
| 4 | `0x0080_0000` | `a_BlendIndices` | `[u32; 4]` | 16 |
| 5 | `0x0100_0000` | `a_BlendWeights` | `[f32; 4]` | 16 |
| 6a | `0x0000_0008` | `a_TexCoord` | `[f32; 2]` | 8 |
| 6b | `0x0000_0020` | `a_TexCoordVec4` | `[f32; 4]` | 16 |

Common verified combinations:
- `0x0000_000f` (48 bytes/vertex): Static 3D mesh (`pos`, `normal`, `tangent4`, `uv`).
- `0x0180_000f` (80 bytes/vertex): Skinned 2D puppet (`pos`, `normal`, `tangent4`, `blend_indices`, `blend_weights`, `uv`).
- `0x0080_0021` (44 bytes/vertex): Channelmap blend submesh (`pos`, `blend_indices`, `uv4`).

Any unknown bit in `vertex_flags` MUST be surfaced explicitly as an error rather than silently misaligning vertex reads.

### 2.4 Coordinate Convention for 2D Puppets
- Vertex `a_Position.xy` is already in local pixel units centered around `(0, 0)` (spanning `[-size.x/2, +size.x/2] × [-size.y/2, +size.y/2]`), with `+X` right and `+Y` up.
- Vertex `a_TexCoord` is normalized `[0, 1] × [0, 1]` over the logical image (`v = 0` at the top `+size.y/2`, `v = 1` at the bottom `-size.y/2`). If the backing `.tex` texture has power-of-two padding (`uv_scale != (1, 1)`), `a_TexCoord` is multiplied component-wise by `uv_scale`.

---

## 3. `MDLS####` — Skeleton Section

Observed version: `MDLS0002`.

| Field | Type | Notes |
|---|---|---|
| `magic` | `[u8; 9]` | `"MDLS0002\0"` |
| `section_end_offset` | `u32` | Absolute byte offset in the file where the next section (`MDLA####`) begins |
| `bone_count` | `u32` | Number of bones in the skeleton hierarchy |
| `bones` | `[BoneRecord; bone_count]` | Bind-pose bone definitions |

### 3.1 `BoneRecord`
1. `name`: Null-terminated UTF-8 string (may be empty `""`).
2. `flags: u32`: Observed `0` or `1`.
3. `parent: i32`: Parent bone index (`-1` for root bones; parents appear before or can be resolved recursively).
4. `matrix_byte_size: u32`: Byte length of the local bind matrix (must be `64` for `16 × f32`).
5. `bind_local_matrix: [f32; 16]`: Column-major `4×4` local bind-pose matrix (translation at indices `12, 13, 14`).
6. `constraints_json`: Null-terminated UTF-8 JSON string (simulation/physics constraints).

### 3.2 Default Assembled Pose (`MDLS0002` Tail)
Immediately following `bones`:
- Two flag bytes (`u8`, `u8`; observed `0, 0`) followed by `has_default_pose: u8`.
- When `has_default_pose != 0`, `bone_count` column-major `4×4` `f32` matrices follow (`64 * bone_count` bytes).
- **Critical Puppet Atlas Semantics**: On multi-part sprite-atlas puppets (where ears, eyes, eyelids, and whiskers are packed in separate regions of the texture), `bind_local_matrix` describes each bone's **atlas bind position** (matching the unskinned vertex coordinates), whereas `default_local_pose` describes the **assembled character pose** that moves detached parts onto the character's body!
- Any trailing bytes up to `section_end_offset` (bone simulation/IK/attachment metadata) are skipped safely via `section_end_offset`.

---

## 3.5 `MDAT####` — Named Puppet Attachment Section

Observed version: `MDAT0001`.

| Field | Type | Notes |
|---|---|---|
| `magic` | `[u8; 9]` | `"MDAT0001\0"` |
| `section_end_offset` | `u32` | Absolute byte offset in the file where the next section (e.g. `MDLE####`, `MDLA####`, or trailing `0x00`) begins |
| `attachment_count` | `u16` | Number of named attachment points |
| `attachments` | `[AttachmentRecord; attachment_count]` | Named attachment definitions |

### `AttachmentRecord`
1. `bone_index: u16`: Index into `MDLS` `bones[]` that drives this attachment.
2. `name`: Null-terminated UTF-8 attachment name (referenced by child objects' `scene.json` `"attachment"` field).
3. `local_matrix: [f32; 16]`: Column-major `4×4` transform in bone-local space (translation in pixels at indices `12, 13, 14`).

At animation time `t`, an attached child layer receives the attachment transform `M_att(t) = W_pose[bone_index](t) * local_matrix` concatenated onto the parent object's world transform before the child's own local transform (`T(origin) * R(angles) * S(scale)`).

---

## 4. `MDLA####` — Animation Section

Observed version: `MDLA0005`.

| Field | Type | Notes |
|---|---|---|
| `magic` | `[u8; 9]` | `"MDLA0005\0"` |
| `section_end_offset` | `u32` | Absolute byte offset of the end of the animation section |
| `animation_count` | `u32` | Number of animation clips |
| `animations` | `[AnimationClip; animation_count]` | Clip data |

### 4.1 `AnimationClip`
1. `id: u32`: Stable animation ID referenced by `scene.json` `animationlayers[].animation`.
2. `unknown_u32_0: u32`: Observed `0`.
3. `name`: Null-terminated UTF-8 clip name.
4. `mode`: Null-terminated UTF-8 playback mode (`"loop"`, `"mirror"`, or `"single"`).
5. `fps: f32`: Playback frame rate (e.g. `30.0`).
6. `frame_count: u32`: Duration in frame intervals (`length`); each track stores `frame_count + 1` sampled keyframes (frames `0..=frame_count` inclusive).
7. `unknown_u32_1: u32`: Observed `0`.
8. `bone_track_count: u32`: Number of per-bone tracks (matches `bone_count`).
9. `bone_tracks[bone_track_count]`:
   - `unknown: u32` (observed `0`)
   - `byte_len: u32` (must be a multiple of `36` bytes = `9 × f32` per frame)
   - `frames: Vec<BoneKeyframe>`, where each keyframe is:
     - `position: [f32; 3]` (`tx, ty, tz`)
     - `rotation: [f32; 3]` (`rx, ry, rz` Euler angles in **radians**)
     - `scale: [f32; 3]` (`sx, sy, sz`)
10. `extra_track_count: u32`: Number of auxiliary scalar tracks (e.g. texture channelmap blend weights).
11. `extra_tracks[extra_track_count]`:
    - `unknown: u32`
    - `byte_len: u32` (multiple of `4` bytes)
    - `values: Vec<f32>`
12. **Clip trailer (`MDLA0005`)**: 30 trailing bytes (observed all-zero on `MDLA0005`) separating consecutive clips (and preceding `section_end_offset` after the last clip).

---

## 5. Skinning & Animation Layer Blending Math

1. **Inverse Bind Matrices**:
   For each bone `i`, compute world bind matrix `W_bind[i] = W_bind[parent(i)] * M_bind_local[i]` (with `W_bind[-1] = I`), and `M_inv_bind[i] = inverse(W_bind[i])`.
2. **Base Pose**:
   Decompose `default_local_pose[i]` (falling back to `bind_local_matrix[i]` if absent) into `(pos_base, rot_base, scale_base)`.
3. **Animation Layer Evaluation** (iterating `scene.json` `animationlayers` where `visible == true`):
   - Advance playback time: `raw_frame = time_sec * layer.rate * clip.fps`.
   - Wrap according to `clip.mode`:
     - `"loop"`: `raw_frame.rem_euclid(frame_count)`
     - `"mirror"`: triangle-wave bounce across `[0, frame_count]` over period `2 * frame_count`
     - `"single"`: `raw_frame.clamp(0, frame_count)`
   - Linearly interpolate `BoneKeyframe` between `floor(frame)` and `ceil(frame)`.
   - Evaluate `layer.blend` (either a constant `f32`, an animated curve in `blend.animation`, or `blend.value`).
   - Blend into the bone's local `(pos, rot, scale)`:
     - If `layer.additive`:
       - `pos += (kf.pos - pos_base) * w`
       - `rot += (kf.rot - rot_base) * w`
       - `scale += (kf.scale - scale_base) * w`
     - Else (override):
       - `pos = lerp(pos, kf.pos, w)`
       - `rot = lerp(rot, kf.rot, w)`
       - `scale = lerp(scale, kf.scale, w)`
4. **Skinning Matrix**:
   - Compose `M_local[i] = T(pos) * Rz(rot.z) * Ry(rot.y) * Rx(rot.x) * S(scale)`.
   - Compute `W_pose[i] = W_pose[parent(i)] * M_local[i]`.
   - Final skinning matrix: `M_skin[i] = W_pose[i] * M_inv_bind[i]`.
   - Pack the top 3 rows of `M_skin[i]` into GLSL `std140` `mat4x3` (4 column vectors of `vec3`, each padded to 16 bytes = 64 bytes/bone) for `uniform mat4x3 g_Bones[BONECOUNT]`.

---

## 6. Unsupported / Deferred Features (Explicitly Tracked)
- Morph target attributes (`a_PositionVec4`, `MORPHING=1`, `g_Texture5` displacement maps).
- Bone physics / spring constraints (`constraints_json` simulation) and IK solver metadata in the `MDLS0002` tail.
- `puppettexturechannels` (`submesh_kind == 2`, `Cat 5_channelmap.json`) secondary blend-texture pass (parsed into `MdlFile::submeshes` for future wiring; primary skinned submesh renders first in Stage S5).
- Per-bone `SKINNING_ALPHA` (`g_BonesAlpha[BONECOUNT]`).
