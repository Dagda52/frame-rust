//! Reads the files of a wallpaper, which come from strangers, without waiting for ever or filling the
//! memory: only regular files (no pipe, device or folder) up to a given size.

use std::fs::OpenOptions;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::Path;

/// Largest manifest: `project.json`, `stream.json`.
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// Largest loose asset: a texture, a model, `scene.json`, a shader.
pub const MAX_ASSET_BYTES: u64 = 1024 * 1024 * 1024;
/// Largest `.pkg` archive; its 32-bit offsets cannot address more.
pub const MAX_PACKAGE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Reads a regular file of at most `max` bytes. The size is counted while reading, so a file that
/// grows or reports a wrong length is limited too.
pub fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        /// `O_NONBLOCK`, so that a pipe without a writer cannot hold the thread in `open`.
        const O_NONBLOCK: i32 = 0o4000;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut bytes = Vec::with_capacity(metadata.len().min(max) as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(Error::new(
            ErrorKind::FileTooLarge,
            format!("larger than {max} bytes"),
        ));
    }
    Ok(bytes)
}

/// [`read_file`] for UTF-8 text.
pub fn read_text_file(path: &Path, max: u64) -> Result<String> {
    String::from_utf8(read_file(path, max)?).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_regular_files_up_to_the_limit() {
        let dir = std::env::temp_dir().join(format!("frame-scene-files-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        fs::write(&path, "abcd").unwrap();
        assert_eq!(read_file(&path, 4).unwrap(), b"abcd");
        assert_eq!(read_text_file(&path, 4).unwrap(), "abcd");
        assert!(read_file(&path, 3).is_err());
        fs::write(&path, [0xff]).unwrap();
        assert!(read_text_file(&path, 4).is_err());
        assert!(read_file(&dir, 4).is_err());
        assert!(read_file(&dir.join("none"), 4).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn special_and_growing_files_do_not_block_or_fill_the_memory() {
        use std::io::Write;
        use std::sync::atomic::{AtomicBool, Ordering};

        for device in ["/dev/zero", "/dev/null"] {
            assert!(read_file(Path::new(device), 1 << 20).is_err());
        }
        // Reports a length of 0 but has content.
        assert!(
            !read_file(Path::new("/proc/self/status"), 1 << 20)
                .unwrap()
                .is_empty()
        );
        assert!(read_file(Path::new("/proc/self/status"), 8).is_err());

        let dir = std::env::temp_dir().join(format!("frame-scene-grow-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pipe = dir.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.is_ok_and(|s| s.success()));
        assert!(read_file(&pipe, 1 << 20).is_err());

        let path = dir.join("grows");
        let mut file = fs::File::create(&path).unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // At most 256 MiB, should the reader follow it to the end.
                for _ in 0..4096 {
                    if stop.load(Ordering::Relaxed) || file.write_all(&[7; 65_536]).is_err() {
                        break;
                    }
                }
            });
            while fs::metadata(&path).unwrap().len() < 1 << 20 {
                std::thread::yield_now();
            }
            let result = read_file(&path, 1 << 20);
            stop.store(true, Ordering::Relaxed);
            assert!(result.is_err());
        });
        let _ = fs::remove_dir_all(dir);
    }
}
