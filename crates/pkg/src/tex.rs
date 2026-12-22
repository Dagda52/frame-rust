//! Clean-room `.tex` (`TEXV*` / `TEXI0001` / `TEXB0001`–`TEXB0004` / `TEXS0001`–`TEXS0003`)
//! parser and PNG decoder implemented strictly from `docs/formats/tex.md`.

use std::fs;
use std::path::Path;

use image::RgbaImage;

use crate::dxt::{decode_dxt1, decode_dxt3, decode_dxt5};
use crate::error::{PkgError, Result};
use crate::reader::BinReader;

const MAX_MAGIC_STRING: usize = 16;
const MAX_JSON_LEN: usize = 64 * 1024;
const MAX_IMAGES: u32 = 4096;
const MAX_MIPMAPS: u32 = 32;
const MAX_SPRITE_FRAMES: u32 = 16_384;
const MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024; // 256 MiB safety cap
/// Safety cap for one image with its mipmaps. The largest image the cap above admits, 8192x8192
/// RGBA, takes 341 MiB with mipmaps.
const MAX_IMAGE_DECOMPRESSED_BYTES: usize = 512 * 1024 * 1024;
/// Longest side of an embedded picture, the largest texture of desktop GPUs.
const MAX_IMAGE_SIDE: u32 = 16_384;
/// Safety cap for a file with several images, the pages of an animated texture: 16 pages of
/// 4096x4096 RGBA, which is 96 frames of 1080p, or 64 such pages in DXT5.
const MAX_ATLAS_DECOMPRESSED_BYTES: usize = 1024 * 1024 * 1024;

/// Pixel / compression format identified by `TEXI0001.format_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexFormat {
    /// `0`: Uncompressed 32-bit RGBA8888.
    Rgba8888,
    /// `4`: BC3 / DXT5 block compressed.
    Dxt5,
    /// `6`: BC2 / DXT3 block compressed.
    Dxt3,
    /// `7`: BC1 / DXT1 block compressed.
    Dxt1,
    /// `8`: 2-channel 16-bit RG88.
    Rg88,
    /// `9`: Single-channel 8-bit R8.
    R8,
    /// Any format ID not yet supported for CPU decoding (never silently coerced!).
    Unsupported(u32),
}

impl TexFormat {
    /// Maps a raw `TEXI0001` format integer to [`TexFormat`].
    #[must_use]
    pub const fn from_id(id: u32) -> Self {
        match id {
            0 => Self::Rgba8888,
            4 => Self::Dxt5,
            6 => Self::Dxt3,
            7 => Self::Dxt1,
            8 => Self::Rg88,
            9 => Self::R8,
            other => Self::Unsupported(other),
        }
    }

    /// Returns the raw integer format ID.
    #[must_use]
    pub const fn raw_id(self) -> u32 {
        match self {
            Self::Rgba8888 => 0,
            Self::Dxt5 => 4,
            Self::Dxt3 => 6,
            Self::Dxt1 => 7,
            Self::Rg88 => 8,
            Self::R8 => 9,
            Self::Unsupported(id) => id,
        }
    }

    /// Returns `true` if `frame-pkg` can decode this pixel format to RGBA8 / PNG.
    #[must_use]
    pub const fn is_supported_for_png(self) -> bool {
        !matches!(self, Self::Unsupported(_))
    }
}

/// Known `TEXI0001` flag bits.
pub const TEX_FLAG_NO_INTERPOLATION: u32 = 0x01;
/// Clamp UVs flag.
pub const TEX_FLAG_CLAMP_UVS: u32 = 0x02;
/// Animated GIF / spritesheet flag (`TEXS` block follows).
pub const TEX_FLAG_IS_GIF: u32 = 0x04;
/// Placeholder texture flag.
pub const TEX_FLAG_PLACEHOLDER: u32 = 0x08;
/// Disable mipmap generation (`"nomip": true` in `.tex-json`).
pub const TEX_FLAG_NO_MIP: u32 = 0x10;
/// Video-backed texture flag (`"isvideotexture"`).
pub const TEX_FLAG_IS_VIDEO_TEXTURE: u32 = 0x20;
/// sRGB color space hint flag.
pub const TEX_FLAG_SRGB: u32 = 0x40;
/// 3D / volumetric texture flag.
pub const TEX_FLAG_IS_3D: u32 = 0x80;
const ALL_KNOWN_TEX_FLAGS: u32 = TEX_FLAG_NO_INTERPOLATION
    | TEX_FLAG_CLAMP_UVS
    | TEX_FLAG_IS_GIF
    | TEX_FLAG_PLACEHOLDER
    | TEX_FLAG_NO_MIP
    | TEX_FLAG_IS_VIDEO_TEXTURE
    | TEX_FLAG_SRGB
    | TEX_FLAG_IS_3D;

/// `TEXB` container revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexContainerVersion {
    /// `TEXB0001`
    V1,
    /// `TEXB0002`
    V2,
    /// `TEXB0003`
    V3,
    /// `TEXB0004`
    V4,
}

/// Parsed `TEXI0001` metadata header.
#[derive(Debug, Clone)]
pub struct TexHeader {
    /// Top-level version magic (e.g. `"TEXV0005"`).
    pub version_magic: String,
    /// Info block magic (`"TEXI0001"`).
    pub info_magic: String,
    /// Pixel/compression format.
    pub format: TexFormat,
    /// Raw bitmask of flags from `TEXI0001`.
    pub flags_raw: u32,
    /// Allocated GPU texture width (often power-of-two padded).
    pub texture_width: u32,
    /// Allocated GPU texture height.
    pub texture_height: u32,
    /// Visible source image width.
    pub image_width: u32,
    /// Visible source image height.
    pub image_height: u32,
    /// Reserved/unknown metadata integer (`unk_int0`).
    pub unk_int0: u32,
}

impl TexHeader {
    /// Returns any unrecognized flag bits set in `flags_raw` (0 if all bits are known).
    #[must_use]
    pub const fn unknown_flag_bits(&self) -> u32 {
        self.flags_raw & !ALL_KNOWN_TEX_FLAGS
    }

    /// Returns `true` if the `IS_GIF` flag bit is set.
    #[must_use]
    pub const fn is_gif(&self) -> bool {
        (self.flags_raw & TEX_FLAG_IS_GIF) != 0
    }

    /// Returns `true` if the `IS_VIDEO_TEXTURE` flag bit is set.
    #[must_use]
    pub const fn is_video_flag(&self) -> bool {
        (self.flags_raw & TEX_FLAG_IS_VIDEO_TEXTURE) != 0
    }
}

/// One mipmap level inside a `.tex` image.
#[derive(Debug, Clone)]
pub struct TexMipmap {
    /// Mipmap width in pixels.
    pub width: u32,
    /// Mipmap height in pixels.
    pub height: u32,
    /// Whether the on-disk payload was LZ4 block compressed.
    pub was_lz4_compressed: bool,
    /// Optional `TEXB0004` condition JSON string.
    pub condition_json: Option<String>,
    /// Decompressed raw payload bytes (ready for GPU upload or CPU decoding).
    pub data: Vec<u8>,
}

/// One image (or animation frame atlas) inside a `.tex` container.
#[derive(Debug, Clone)]
pub struct TexImage {
    /// Mipmap chain (`mipmaps[0]` is the full-resolution top mip).
    pub mipmaps: Vec<TexMipmap>,
}

/// One frame entry in a `TEXS` spritesheet table.
#[derive(Debug, Clone)]
pub struct TexSpriteFrame {
    /// Index into `TexFile::images`.
    pub image_id: u32,
    /// Frame duration in seconds.
    pub frame_time: f32,
    /// Top-left X coordinate.
    pub x: f32,
    /// Top-left Y coordinate.
    pub y: f32,
    /// Frame X axis width vector component.
    pub width: f32,
    /// Frame Y shear/rotation component.
    pub width_y: f32,
    /// Frame X shear/rotation component.
    pub height_x: f32,
    /// Frame Y axis height vector component.
    pub height: f32,
}

/// Optional `TEXS` spritesheet / animated GIF metadata.
#[derive(Debug, Clone)]
pub struct TexSpritesheet {
    /// Magic string (`"TEXS0001"`, `"TEXS0002"`, or `"TEXS0003"`).
    pub magic: String,
    /// Optional logical canvas width (`TEXS0003`).
    pub gif_width: Option<u32>,
    /// Optional logical canvas height (`TEXS0003`).
    pub gif_height: Option<u32>,
    /// Animation frames.
    pub frames: Vec<TexSpriteFrame>,
}

/// Decoded RGBA8 image returned by [`TexFile::decode_image_to_rgba`].
#[derive(Debug, Clone)]
pub struct DecodedRgbaImage {
    /// Output width (cropped to `image_width` when padded).
    pub width: u32,
    /// Output height (cropped to `image_height` when padded).
    pub height: u32,
    /// Tightly packed RGBA8 pixel buffer (`width * height * 4` bytes).
    pub pixels: Vec<u8>,
    /// True if decoded from an embedded standard image codec (PNG/JPEG/GIF/WebP) rather than GPU blocks.
    pub decoded_via_embedded_codec: bool,
}

/// Fully parsed `.tex` file.
#[derive(Debug, Clone)]
pub struct TexFile {
    /// Parsed `TEXV` + `TEXI` header.
    pub header: TexHeader,
    /// `TEXB` container version.
    pub container_version: TexContainerVersion,
    /// Raw `TEXB` magic string.
    pub container_magic: String,
    /// Optional `FreeImageFormat` ID (`TEXB0003` / `TEXB0004`; `-1` means raw/DXT GPU pixels).
    pub free_image_format: i32,
    /// Whether `TEXB0004` flagged an embedded MP4 video stream.
    pub is_video_mp4: bool,
    /// Contained images and their mipmaps.
    pub images: Vec<TexImage>,
    /// Optional spritesheet animation table (`TEXS*`).
    pub spritesheet: Option<TexSpritesheet>,
    /// Number of unconsumed trailing bytes (non-zero indicates an unknown trailing block).
    pub trailing_bytes: usize,
}

impl TexFile {
    /// Reads and parses a `.tex` file from disk.
    pub fn open(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).map_err(|source| PkgError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_bytes(&bytes)
    }

    /// Parses a `.tex` binary buffer from memory.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_capped(bytes, usize::MAX)
    }

    /// Like [`Self::from_bytes`], but fails when the images take more than `max_unpacked` bytes
    /// after LZ4 decompression.
    pub fn from_bytes_capped(bytes: &[u8], max_unpacked: usize) -> Result<Self> {
        let mut r = BinReader::new(bytes);

        let version_magic = r.read_nul_string(MAX_MAGIC_STRING, "tex_version_magic")?;
        if !matches!(
            version_magic.as_str(),
            "TEXV0001" | "TEXV0002" | "TEXV0003" | "TEXV0004" | "TEXV0005"
        ) {
            return Err(PkgError::UnsupportedTexMagic {
                expected: "TEXV",
                found: version_magic,
            });
        }

        let info_magic = r.read_nul_string(MAX_MAGIC_STRING, "tex_info_magic")?;
        if info_magic != "TEXI0001" {
            return Err(PkgError::UnsupportedTexMagic {
                expected: "TEXI",
                found: info_magic,
            });
        }

        let format_id = r.read_u32("texi_format")?;
        let flags_raw = r.read_u32("texi_flags")?;
        let texture_width = r.read_u32("texi_texture_width")?;
        let texture_height = r.read_u32("texi_texture_height")?;
        let image_width = r.read_u32("texi_image_width")?;
        let image_height = r.read_u32("texi_image_height")?;
        let unk_int0 = r.read_u32("texi_unk_int0")?;

        let header = TexHeader {
            version_magic,
            info_magic,
            format: TexFormat::from_id(format_id),
            flags_raw,
            texture_width,
            texture_height,
            image_width,
            image_height,
            unk_int0,
        };

        let container_magic = r.read_nul_string(MAX_MAGIC_STRING, "texb_magic")?;
        let container_version = match container_magic.as_str() {
            "TEXB0001" => TexContainerVersion::V1,
            "TEXB0002" => TexContainerVersion::V2,
            "TEXB0003" => TexContainerVersion::V3,
            "TEXB0004" => TexContainerVersion::V4,
            _ => {
                return Err(PkgError::UnsupportedTexMagic {
                    expected: "TEXB",
                    found: container_magic,
                });
            }
        };

        let image_count = r.read_u32("texb_image_count")?;
        if image_count > MAX_IMAGES {
            return Err(PkgError::OutOfBounds {
                context: format!("texb image_count {image_count} exceeds cap {MAX_IMAGES}"),
            });
        }

        let free_image_format = match container_version {
            TexContainerVersion::V1 | TexContainerVersion::V2 => -1,
            TexContainerVersion::V3 | TexContainerVersion::V4 => {
                r.read_i32("texb_free_image_fmt")?
            }
        };

        let is_video_mp4 = match container_version {
            TexContainerVersion::V4 => {
                let flag = r.read_u32("texb_is_video_mp4")?;
                flag != 0 && free_image_format == -1
            }
            _ => false,
        };

        let total_cap = max_unpacked.min(if image_count > 1 {
            MAX_ATLAS_DECOMPRESSED_BYTES
        } else {
            MAX_IMAGE_DECOMPRESSED_BYTES
        });
        // Embedded pictures and videos, 3D textures and formats not known here have other sizes.
        let is_plain_pixels = free_image_format < 0
            && !is_video_mp4
            && !header.is_video_flag()
            && (header.flags_raw & TEX_FLAG_IS_3D) == 0
            && header.format.is_supported_for_png();
        let mut images = Vec::with_capacity(image_count as usize);
        let mut total_decompressed = 0usize;
        for _ in 0..image_count {
            let mipmap_count = r.read_u32("tex_mipmap_count")?;
            if mipmap_count > MAX_MIPMAPS {
                return Err(PkgError::OutOfBounds {
                    context: format!("tex mipmap_count {mipmap_count} exceeds cap {MAX_MIPMAPS}"),
                });
            }
            let mut mipmaps = Vec::with_capacity(mipmap_count as usize);
            for _ in 0..mipmap_count {
                // Empirically verified against real Workshop `TEXB0004` files (`PKGV0022`):
                // when `is_video_mp4 == false`, `TEXB0004` mipmaps use the exact same header
                // layout as `TEXB0003`; the extra metadata prefix only appears on video streams.
                let condition_json = if container_version == TexContainerVersion::V4 && is_video_mp4
                {
                    let _param1 = r.read_u32("texb4_param1")?;
                    let _param2 = r.read_u32("texb4_param2")?;
                    let cond = r.read_nul_string(MAX_JSON_LEN, "texb4_condition_json")?;
                    let _param3 = r.read_u32("texb4_param3")?;
                    if cond.is_empty() { None } else { Some(cond) }
                } else {
                    None
                };

                let width = r.read_u32("mip_width")?;
                let height = r.read_u32("mip_height")?;

                let (was_lz4_compressed, decompressed_size) = match container_version {
                    TexContainerVersion::V1 => (false, 0usize),
                    TexContainerVersion::V2 | TexContainerVersion::V3 | TexContainerVersion::V4 => {
                        let lz4_flag = r.read_u32("mip_is_lz4")?;
                        let decomp = r.read_u32("mip_decompressed_bytes")? as usize;
                        (lz4_flag != 0, decomp)
                    }
                };

                let byte_count = r.read_u32("mip_byte_count")? as usize;
                let raw_slice = r.read_exact(byte_count, "mip_payload")?;

                let data = if was_lz4_compressed {
                    if decompressed_size > MAX_DECOMPRESSED_BYTES {
                        return Err(PkgError::OutOfBounds {
                            context: format!(
                                "LZ4 decompressed size {decompressed_size} exceeds safety cap"
                            ),
                        });
                    }
                    // LZ4 keeps the start of a file readable, so an MP4 without its flags shows.
                    let start = &raw_slice[..raw_slice.len().min(32)];
                    let is_mp4 = start.windows(4).any(|w| w == b"ftyp");
                    if is_plain_pixels
                        && !is_mp4
                        && decompressed_size > largest_mip_bytes(width, height)
                    {
                        return Err(PkgError::OutOfBounds {
                            context: format!(
                                "LZ4 decompressed size {decompressed_size} is too large for a \
                                 {width}x{height} mipmap"
                            ),
                        });
                    }
                    total_decompressed = total_decompressed.saturating_add(decompressed_size);
                    if total_decompressed > total_cap {
                        return Err(PkgError::OutOfBounds {
                            context: format!(
                                "LZ4 decompressed images exceed the total safety cap of \
                                 {total_cap} bytes"
                            ),
                        });
                    }
                    lz4_flex::block::decompress(raw_slice, decompressed_size)
                        .map_err(|e| PkgError::Lz4Decompress(e.to_string()))?
                } else {
                    raw_slice.to_vec()
                };

                mipmaps.push(TexMipmap {
                    width,
                    height,
                    was_lz4_compressed,
                    condition_json,
                    data,
                });
            }
            images.push(TexImage { mipmaps });
        }

        let spritesheet = if r.remaining() >= 9 && r.peek_slice(4) == Some(b"TEXS") {
            Some(parse_spritesheet(&mut r)?)
        } else {
            None
        };

        let trailing_bytes = r.remaining();

        Ok(Self {
            header,
            container_version,
            container_magic,
            free_image_format,
            is_video_mp4,
            images,
            spritesheet,
            trailing_bytes,
        })
    }

    /// Returns raw embedded MP4 video bytes when this `.tex` container carries an MP4 video stream
    /// (`TEXB0004` with `is_video_mp4 == true`, or `TEX_FLAG_IS_VIDEO_TEXTURE` + ISO BMFF `ftyp` payload).
    #[must_use]
    pub fn video_mp4_bytes(&self) -> Option<&[u8]> {
        let mip = self.images.first()?.mipmaps.first()?;
        if mip.data.is_empty() {
            return None;
        }
        if self.is_video_mp4
            || (self.header.is_video_flag()
                && self.free_image_format < 0
                && looks_like_mp4(&mip.data))
            || looks_like_mp4(&mip.data)
        {
            Some(&mip.data)
        } else {
            None
        }
    }

    /// Decodes image `image_index` (top mipmap level 0) into tightly packed RGBA8 pixels,
    /// cropping power-of-two GPU padding back to `image_width x image_height` when applicable.
    pub fn decode_image_to_rgba(&self, image_index: usize) -> Result<DecodedRgbaImage> {
        if self.is_video_mp4
            || (self.header.is_video_flag() && self.free_image_format < 0)
            || self.video_mp4_bytes().is_some()
        {
            return Err(PkgError::EmbeddedVideoTexture);
        }

        let img = self
            .images
            .get(image_index)
            .ok_or(PkgError::MissingImageData("image index out of range"))?;
        let mip = img
            .mipmaps
            .first()
            .ok_or(PkgError::MissingImageData("image contains zero mipmaps"))?;

        // Handle embedded FreeImage codecs (`TEXB0003`/`TEXB0004` with free_image_format >= 0)
        // or payloads beginning with standard PNG/JPEG/GIF/WebP/BMP/TIFF/HDR magic bytes.
        if self.free_image_format >= 0 || looks_like_encoded_image(&mip.data) {
            let decode = |format| {
                embedded_reader(&mip.data, format)
                    .and_then(|reader| reader.decode().map_err(|e| e.to_string()))
            };
            let rgba = decode(None)
                .or_else(|first_err| {
                    // TGA (`FIF_TARGA = 17`) has no leading magic header, so it is not guessed
                    // and requires an explicit format hint.
                    if self.free_image_format == 17 {
                        decode(Some(image::ImageFormat::Tga))
                    } else {
                        Err(first_err)
                    }
                })
                .map_err(|e| PkgError::ImageCodec(format!("embedded codec decode failed: {e}")))?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            return Ok(DecodedRgbaImage {
                width: w,
                height: h,
                pixels: rgba.into_raw(),
                decoded_via_embedded_codec: true,
            });
        }

        let mip_w = mip.width;
        let mip_h = mip.height;
        let full_rgba = match self.header.format {
            TexFormat::Rgba8888 => {
                let expected = (mip_w as usize)
                    .checked_mul(mip_h as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| PkgError::OutOfBounds {
                        context: "RGBA8888 dimensions overflow".to_string(),
                    })?;
                if mip.data.len() < expected {
                    return Err(PkgError::OutOfBounds {
                        context: format!(
                            "RGBA8888 mipmap too small: {} < {expected}",
                            mip.data.len()
                        ),
                    });
                }
                mip.data[..expected].to_vec()
            }
            TexFormat::Dxt1 => decode_dxt1(&mip.data, mip_w, mip_h)?,
            TexFormat::Dxt3 => decode_dxt3(&mip.data, mip_w, mip_h)?,
            TexFormat::Dxt5 => decode_dxt5(&mip.data, mip_w, mip_h)?,
            TexFormat::Rg88 => {
                let expected = (mip_w as usize)
                    .checked_mul(mip_h as usize)
                    .and_then(|n| n.checked_mul(2))
                    .ok_or_else(|| PkgError::OutOfBounds {
                        context: "RG88 dimensions overflow".to_string(),
                    })?;
                if mip.data.len() < expected {
                    return Err(PkgError::OutOfBounds {
                        context: format!("RG88 mipmap too small: {} < {expected}", mip.data.len()),
                    });
                }
                let mut out = Vec::with_capacity(expected * 2);
                for pair in mip.data[..expected].as_chunks::<2>().0 {
                    out.extend_from_slice(&[pair[0], pair[1], 0, 255]);
                }
                out
            }
            TexFormat::R8 => {
                let expected = (mip_w as usize)
                    .checked_mul(mip_h as usize)
                    .ok_or_else(|| PkgError::OutOfBounds {
                        context: "R8 dimensions overflow".to_string(),
                    })?;
                if mip.data.len() < expected {
                    return Err(PkgError::OutOfBounds {
                        context: format!("R8 mipmap too small: {} < {expected}", mip.data.len()),
                    });
                }
                let mut out = Vec::with_capacity(expected * 4);
                for &v in &mip.data[..expected] {
                    out.extend_from_slice(&[v, v, v, 255]);
                }
                out
            }
            TexFormat::Unsupported(format_id) => {
                return Err(PkgError::UnsupportedTexFormat { format_id });
            }
        };

        // Crop padded GPU dimensions back to visible image bounds if valid.
        let target_w = if self.header.image_width > 0 && self.header.image_width <= mip_w {
            self.header.image_width
        } else {
            mip_w
        };
        let target_h = if self.header.image_height > 0 && self.header.image_height <= mip_h {
            self.header.image_height
        } else {
            mip_h
        };

        if target_w == mip_w && target_h == mip_h {
            Ok(DecodedRgbaImage {
                width: mip_w,
                height: mip_h,
                pixels: full_rgba,
                decoded_via_embedded_codec: false,
            })
        } else {
            let src_stride = mip_w as usize * 4;
            let dst_stride = target_w as usize * 4;
            let mut cropped = Vec::with_capacity(dst_stride * target_h as usize);
            for row in 0..target_h as usize {
                let start = row * src_stride;
                cropped.extend_from_slice(&full_rgba[start..start + dst_stride]);
            }
            Ok(DecodedRgbaImage {
                width: target_w,
                height: target_h,
                pixels: cropped,
                decoded_via_embedded_codec: false,
            })
        }
    }

    /// Bytes that [`Self::decode_image_to_rgba`] would return for `image_index`, read from the
    /// headers only. `None` when they cannot be read.
    #[must_use]
    pub fn decoded_rgba_bytes(&self, image_index: usize) -> Option<usize> {
        let mip = self.images.get(image_index)?.mipmaps.first()?;
        let size = |format| {
            embedded_reader(&mip.data, format)
                .ok()?
                .into_dimensions()
                .ok()
        };
        let (w, h) = if self.free_image_format >= 0 || looks_like_encoded_image(&mip.data) {
            size(None).or_else(|| {
                (self.free_image_format == 17)
                    .then(|| size(Some(image::ImageFormat::Tga)))
                    .flatten()
            })?
        } else {
            (mip.width, mip.height)
        };
        (w as usize).checked_mul(h as usize)?.checked_mul(4)
    }

    /// Decodes image `image_index` and saves it to `out_path` as a PNG file.
    pub fn write_png(&self, image_index: usize, out_path: &Path) -> Result<(u32, u32)> {
        let decoded = self.decode_image_to_rgba(image_index)?;
        let rgba = RgbaImage::from_raw(decoded.width, decoded.height, decoded.pixels)
            .ok_or_else(|| PkgError::ImageCodec("RGBA pixel buffer dimension mismatch".into()))?;
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|source| PkgError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        rgba.save(out_path)
            .map_err(|e| PkgError::ImageCodec(format!("failed to write PNG: {e}")))?;
        Ok((decoded.width, decoded.height))
    }
}

fn parse_spritesheet(r: &mut BinReader<'_>) -> Result<TexSpritesheet> {
    let magic = r.read_nul_string(MAX_MAGIC_STRING, "texs_magic")?;
    let is_v1 = match magic.as_str() {
        "TEXS0001" => true,
        "TEXS0002" | "TEXS0003" => false,
        _ => {
            return Err(PkgError::UnsupportedTexMagic {
                expected: "TEXS",
                found: magic,
            });
        }
    };

    let frame_count = r.read_u32("texs_frame_count")?;
    if frame_count > MAX_SPRITE_FRAMES {
        return Err(PkgError::OutOfBounds {
            context: format!("texs frame_count {frame_count} exceeds cap {MAX_SPRITE_FRAMES}"),
        });
    }

    let (gif_width, gif_height) = if magic == "TEXS0003" {
        (
            Some(r.read_u32("texs3_gif_width")?),
            Some(r.read_u32("texs3_gif_height")?),
        )
    } else {
        (None, None)
    };

    let mut frames = Vec::with_capacity(frame_count as usize);
    for _ in 0..frame_count {
        let image_id = r.read_u32("texs_frame_image_id")?;
        let frame_time = r.read_f32("texs_frame_time")?;
        let (x, y, width, width_y, height_x, height) = if is_v1 {
            (
                r.read_i32("texs1_x")? as f32,
                r.read_i32("texs1_y")? as f32,
                r.read_i32("texs1_w")? as f32,
                r.read_i32("texs1_wy")? as f32,
                r.read_i32("texs1_hx")? as f32,
                r.read_i32("texs1_h")? as f32,
            )
        } else {
            (
                r.read_f32("texs_x")?,
                r.read_f32("texs_y")?,
                r.read_f32("texs_w")?,
                r.read_f32("texs_wy")?,
                r.read_f32("texs_hx")?,
                r.read_f32("texs_h")?,
            )
        };
        frames.push(TexSpriteFrame {
            image_id,
            frame_time,
            x,
            y,
            width,
            width_y,
            height_x,
            height,
        });
    }

    Ok(TexSpritesheet {
        magic,
        gif_width,
        gif_height,
        frames,
    })
}

/// Upper bound for the pixels of one mipmap: RGBA, the largest known format, with the size rounded
/// up to whole 4x4 blocks. A little extra room keeps padded files loading.
fn largest_mip_bytes(width: u32, height: u32) -> usize {
    let side = |n: u32| (n.max(1) as usize).next_multiple_of(4);
    side(width)
        .saturating_mul(side(height))
        .saturating_mul(4)
        .saturating_add(4096)
}

/// Reader for an embedded picture, of a guessed format if `format` is `None`.
fn embedded_reader(
    data: &[u8],
    format: Option<image::ImageFormat>,
) -> std::result::Result<image::ImageReader<std::io::Cursor<&[u8]>>, String> {
    let data = std::io::Cursor::new(data);
    let mut reader = match format {
        Some(format) => image::ImageReader::with_format(data, format),
        None => image::ImageReader::new(data)
            .with_guessed_format()
            .map_err(|e| e.to_string())?,
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_IMAGE_DECOMPRESSED_BYTES as u64);
    reader.limits(limits);
    Ok(reader)
}

fn looks_like_mp4(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[4..8] == b"ftyp"
}

fn looks_like_encoded_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"BM")
        || bytes.starts_with(b"II*\x00")
        || bytes.starts_with(b"MM\x00*")
        || bytes.starts_with(b"#?RADIANCE")
        || bytes.starts_with(b"#?RGBE")
}

/// Helper to build a synthetic `TEXV0005` + `TEXI0001` + `TEXB0003` binary buffer for unit tests.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_synthetic_tex_v3(
    format_id: u32,
    flags: u32,
    tex_w: u32,
    tex_h: u32,
    img_w: u32,
    img_h: u32,
    free_image_format: i32,
    lz4_compress: bool,
    raw_mip0: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"TEXV0005\0");
    out.extend_from_slice(b"TEXI0001\0");
    out.extend_from_slice(&format_id.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&tex_w.to_le_bytes());
    out.extend_from_slice(&tex_h.to_le_bytes());
    out.extend_from_slice(&img_w.to_le_bytes());
    out.extend_from_slice(&img_h.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // unk_int0

    out.extend_from_slice(b"TEXB0003\0");
    out.extend_from_slice(&1u32.to_le_bytes()); // image_count
    out.extend_from_slice(&free_image_format.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // mipmap_count
    out.extend_from_slice(&tex_w.to_le_bytes());
    out.extend_from_slice(&tex_h.to_le_bytes());

    if lz4_compress {
        let compressed = lz4_flex::block::compress(raw_mip0);
        out.extend_from_slice(&1u32.to_le_bytes()); // is_lz4 = 1
        out.extend_from_slice(&(raw_mip0.len() as u32).to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&compressed);
    } else {
        out.extend_from_slice(&0u32.to_le_bytes()); // is_lz4 = 0
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(raw_mip0.len() as u32).to_le_bytes());
        out.extend_from_slice(raw_mip0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_size_beyond_32_bits_does_not_panic() {
        // 2^30 pixels wide and 0 high: no pixels, but the row size does not fit 32 bits.
        let bytes = build_synthetic_tex_v3(0, 0, 1 << 30, 0, 1 << 30, 1, -1, false, &[]);
        let tex = TexFile::from_bytes(&bytes).unwrap();
        let _ = tex.decode_image_to_rgba(0);
        let bytes = build_synthetic_tex_v3(0, 0, 1 << 30, 0, 5, 1, -1, false, &[]);
        let tex = TexFile::from_bytes(&bytes).unwrap();
        let _ = tex.decode_image_to_rgba(0);
    }

    /// A file of `images` images with one mipmap each that promises to unpack to `promised` bytes.
    fn lz4_tex(images: u32, size: u32, promised: u32) -> Vec<u8> {
        let mut bytes = build_synthetic_tex_v3(0, 0, size, size, size, size, -1, true, &[0; 64]);
        let count_at = 9 + 9 + 28 + 9;
        let first = count_at + 8;
        bytes[count_at..count_at + 4].copy_from_slice(&images.to_le_bytes());
        let promised_at = first + 4 + 12;
        bytes[promised_at..promised_at + 4].copy_from_slice(&promised.to_le_bytes());
        let one = bytes[first..].to_vec();
        for _ in 1..images {
            bytes.extend_from_slice(&one);
        }
        bytes
    }

    #[test]
    fn a_mipmap_cannot_unpack_to_more_than_its_pixels() {
        assert!(TexFile::from_bytes(&lz4_tex(1, 8, 8 * 8 * 4)).is_ok());
        let error = TexFile::from_bytes(&lz4_tex(1, 8, 200 << 20)).unwrap_err();
        assert!(
            error.to_string().contains("too large for a 8x8 mipmap"),
            "{error}"
        );
    }

    /// A gray PNG of `w`x`h` that is a few KB for hundreds of MB of pixels.
    fn flat_png(w: u32, h: u32) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(w, h)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[test]
    fn embedded_pictures_have_a_size_limit() {
        let tex = |w, h| {
            let bytes = build_synthetic_tex_v3(0, 0, w, h, w, h, 13, false, &flat_png(w, h));
            TexFile::from_bytes(&bytes).unwrap()
        };
        // Known from the header, before any pixel is decoded.
        let big = tex(8192, 8192);
        assert!(big.images[0].mipmaps[0].data.len() < 1 << 20);
        assert_eq!(big.decoded_rgba_bytes(0), Some(8192 * 8192 * 4));
        assert_eq!(tex(64, 32).decoded_rgba_bytes(0), Some(64 * 32 * 4));
        assert_eq!(
            tex(16_384, 2).decode_image_to_rgba(0).unwrap().width,
            16_384
        );
        assert!(tex(16_385, 2).decode_image_to_rgba(0).is_err());
        // An 18-byte TGA header alone promises 1 GiB.
        let mut tga = vec![0u8; 18];
        (tga[2], tga[16], tga[17]) = (2, 32, 8);
        tga[12..16].copy_from_slice(&[0, 64, 0, 64]);
        let bytes = build_synthetic_tex_v3(0, 0, 4, 4, 4, 4, 17, false, &tga);
        let tex = TexFile::from_bytes(&bytes).unwrap();
        assert_eq!(tex.decoded_rgba_bytes(0), Some(16_384 * 16_384 * 4));
        assert!(tex.decode_image_to_rgba(0).is_err());
    }

    #[test]
    fn the_images_of_one_file_have_a_total_limit() {
        // 4096x4096 RGBA pages, 64 MiB each.
        let page = 4096 * 4096 * 4;
        assert!(TexFile::from_bytes(&lz4_tex(16, 4096, page)).is_ok());
        let error = TexFile::from_bytes(&lz4_tex(17, 4096, page)).unwrap_err();
        assert!(error.to_string().contains("total safety cap"), "{error}");
        let capped = |cap| TexFile::from_bytes_capped(&lz4_tex(2, 4096, page), cap);
        assert!(capped(128 << 20).is_ok());
        assert!(capped((128 << 20) - 1).is_err());
    }

    #[test]
    fn decodes_lz4_compressed_dxt5_tex_with_padding_crop() {
        // 8x8 padded texture (4 BC3 blocks) representing a 6x5 visible image.
        let block = [
            255, 0, 0, 0, 0, 0, 0, 0, // alpha = 255
            0x00, 0xF8, 0x00, 0x00, 0, 0, 0, 0, // red
        ];
        let mut raw_dxt5 = Vec::with_capacity(64);
        for _ in 0..4 {
            raw_dxt5.extend_from_slice(&block);
        }

        let tex_bytes = build_synthetic_tex_v3(4, TEX_FLAG_SRGB, 8, 8, 6, 5, -1, true, &raw_dxt5);
        let tex = TexFile::from_bytes(&tex_bytes).expect("valid LZ4 DXT5 tex");
        assert_eq!(tex.header.format, TexFormat::Dxt5);
        assert_eq!(tex.header.unknown_flag_bits(), 0);
        assert!(tex.images[0].mipmaps[0].was_lz4_compressed);

        let decoded = tex.decode_image_to_rgba(0).expect("decode to RGBA8");
        assert_eq!((decoded.width, decoded.height), (6, 5));
        assert_eq!(decoded.pixels.len(), 6 * 5 * 4);
        assert_eq!(&decoded.pixels[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn explicitly_reports_unsupported_tex_format_id() {
        let tex_bytes = build_synthetic_tex_v3(99, 0, 4, 4, 4, 4, -1, false, &[0u8; 16]);
        let tex = TexFile::from_bytes(&tex_bytes).expect("header parses cleanly");
        assert_eq!(tex.header.format, TexFormat::Unsupported(99));
        assert!(matches!(
            tex.decode_image_to_rgba(0),
            Err(PkgError::UnsupportedTexFormat { format_id: 99 })
        ));
    }

    #[test]
    fn decodes_r8_and_rg88_and_embedded_png_tex() {
        // R8 2x2
        let r8_tex = build_synthetic_tex_v3(9, 0, 2, 2, 2, 2, -1, false, &[10, 20, 30, 40]);
        let decoded_r8 = TexFile::from_bytes(&r8_tex)
            .unwrap()
            .decode_image_to_rgba(0)
            .unwrap();
        assert_eq!(&decoded_r8.pixels[0..4], &[10, 10, 10, 255]);

        // RG88 2x1
        let rg_tex = build_synthetic_tex_v3(8, 0, 2, 1, 2, 1, -1, false, &[11, 22, 33, 44]);
        let decoded_rg = TexFile::from_bytes(&rg_tex)
            .unwrap()
            .decode_image_to_rgba(0)
            .unwrap();
        assert_eq!(&decoded_rg.pixels[0..4], &[11, 22, 0, 255]);

        // Embedded PNG (FreeImageFormat::PNG = 13)
        let img = RgbaImage::from_pixel(3, 2, image::Rgba([12, 34, 56, 255]));
        let mut png_buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png_buf, image::ImageFormat::Png).unwrap();
        let embedded_tex =
            build_synthetic_tex_v3(0, 0, 3, 2, 3, 2, 13, false, &png_buf.into_inner());
        let decoded_png = TexFile::from_bytes(&embedded_tex)
            .unwrap()
            .decode_image_to_rgba(0)
            .unwrap();
        assert!(decoded_png.decoded_via_embedded_codec);
        assert_eq!((decoded_png.width, decoded_png.height), (3, 2));
        assert_eq!(&decoded_png.pixels[0..4], &[12, 34, 56, 255]);
    }

    #[test]
    fn exposes_embedded_mp4_payload_from_texb0004_video_texture() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"TEXV0005\0");
        buf.extend_from_slice(b"TEXI0001\0");
        buf.extend_from_slice(&0u32.to_le_bytes()); // Rgba8888
        buf.extend_from_slice(&TEX_FLAG_IS_VIDEO_TEXTURE.to_le_bytes());
        buf.extend_from_slice(&640u32.to_le_bytes());
        buf.extend_from_slice(&360u32.to_le_bytes());
        buf.extend_from_slice(&640u32.to_le_bytes());
        buf.extend_from_slice(&360u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(b"TEXB0004\0");
        buf.extend_from_slice(&1u32.to_le_bytes()); // 1 image
        buf.extend_from_slice(&(-1i32).to_le_bytes()); // free_image_format
        buf.extend_from_slice(&1u32.to_le_bytes()); // is_video_mp4 = 1
        buf.extend_from_slice(&1u32.to_le_bytes()); // 1 mipmap
        buf.extend_from_slice(&0u32.to_le_bytes()); // param1
        buf.extend_from_slice(&0u32.to_le_bytes()); // param2
        buf.push(0); // empty condition_json
        buf.extend_from_slice(&0u32.to_le_bytes()); // param3
        buf.extend_from_slice(&640u32.to_le_bytes());
        buf.extend_from_slice(&360u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // not lz4
        buf.extend_from_slice(&0u32.to_le_bytes());
        let fake_mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        buf.extend_from_slice(&(fake_mp4.len() as u32).to_le_bytes());
        buf.extend_from_slice(fake_mp4);

        let parsed = TexFile::from_bytes(&buf).expect("parse TEXB0004 MP4");
        assert!(parsed.is_video_mp4);
        assert_eq!(parsed.video_mp4_bytes(), Some(fake_mp4.as_slice()));

        // Embedded MP4 stored inside TEXB0003 without `is_video_mp4` or video flag must still
        // be recognized as video and never reinterpreted as raw RGBA8888 noise.
        let unflagged_mp4_tex = build_synthetic_tex_v3(0, 0, 2, 2, 2, 2, -1, false, fake_mp4);
        let parsed_unflagged = TexFile::from_bytes(&unflagged_mp4_tex).expect("parse unflagged");
        assert!(!parsed_unflagged.is_video_mp4);
        assert_eq!(
            parsed_unflagged.video_mp4_bytes(),
            Some(fake_mp4.as_slice())
        );
        assert!(matches!(
            parsed_unflagged.decode_image_to_rgba(0),
            Err(PkgError::EmbeddedVideoTexture)
        ));
    }
}
