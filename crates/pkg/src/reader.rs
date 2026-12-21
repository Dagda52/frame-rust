//! Safe, bounds-checked little-endian binary reader for `.pkg` and `.tex` streams.

use crate::error::{PkgError, Result};

/// Zero-copy cursor over an immutable byte slice.
pub(crate) struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    #[must_use]
    pub const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[must_use]
    pub const fn position(&self) -> usize {
        self.pos
    }

    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn seek(&mut self, offset: usize, context: &'static str) -> Result<()> {
        if offset > self.data.len() {
            return Err(PkgError::UnexpectedEof {
                context,
                offset: self.pos,
            });
        }
        self.pos = offset;
        Ok(())
    }

    pub fn read_u8(&mut self, context: &'static str) -> Result<u8> {
        let b = self.read_exact(1, context)?;
        Ok(b[0])
    }

    #[must_use]
    pub fn peek_slice(&self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        self.data.get(self.pos..end)
    }

    pub fn read_exact(&mut self, len: usize, context: &'static str) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(len).ok_or(PkgError::UnexpectedEof {
            context,
            offset: self.pos,
        })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(PkgError::UnexpectedEof {
                context,
                offset: self.pos,
            })?;
        self.pos = end;
        Ok(slice)
    }

    pub fn read_u16(&mut self, context: &'static str) -> Result<u16> {
        let b = self.read_exact(2, context)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn read_u32(&mut self, context: &'static str) -> Result<u32> {
        let b = self.read_exact(4, context)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_i32(&mut self, context: &'static str) -> Result<i32> {
        let b = self.read_exact(4, context)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_f32(&mut self, context: &'static str) -> Result<f32> {
        let b = self.read_exact(4, context)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Reads a `u32` byte-length-prefixed UTF-8 string capped at `max_len`.
    pub fn read_len_prefixed_string(
        &mut self,
        max_len: usize,
        context: &'static str,
    ) -> Result<String> {
        let len = self.read_u32(context)? as usize;
        if len > max_len {
            return Err(PkgError::OutOfBounds {
                context: format!("{context} length {len} exceeds cap {max_len}"),
            });
        }
        let bytes = self.read_exact(len, context)?;
        let s = std::str::from_utf8(bytes).map_err(|_| PkgError::InvalidUtf8 { context })?;
        Ok(s.to_string())
    }

    /// Reads a NUL-terminated UTF-8 string (consuming the trailing NUL byte), capped at `max_len`.
    pub fn read_nul_string(&mut self, max_len: usize, context: &'static str) -> Result<String> {
        let rest = &self.data[self.pos..];
        let search_limit = rest.len().min(max_len.saturating_add(1));
        let nul_idx = rest[..search_limit]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| {
                if rest.len() > max_len {
                    PkgError::OutOfBounds {
                        context: format!("{context} missing NUL terminator within {max_len} bytes"),
                    }
                } else {
                    PkgError::UnexpectedEof {
                        context,
                        offset: self.pos,
                    }
                }
            })?;
        let slice = &rest[..nul_idx];
        self.pos += nul_idx + 1;
        let s = std::str::from_utf8(slice).map_err(|_| PkgError::InvalidUtf8 { context })?;
        Ok(s.to_string())
    }
}
