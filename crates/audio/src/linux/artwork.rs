//! Album art named by `mpris:artUrl`: a `file://` path or an `https://` URL.
//!
//! The URL comes from whatever player is running, so it is untrusted. Only those two schemes are
//! read. A file must be a regular file; a download follows no redirect, goes only to public
//! addresses (checked after name resolution) and is not made at all while a proxy variable is
//! set. Both are bounded by [`MAX_BYTES`] and a download by [`TIMEOUT`], and the result is used
//! only if it starts like a PNG, JPEG or WebP image. Decoding (with its own pixel limits) is the
//! renderer's job.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Duration;

use ureq::config::Config;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Largest picture read, the same as the Windows monitor's thumbnail ceiling.
pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Upper bound on one download, from name resolution to the last byte.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Longest URL looked at.
pub(super) const MAX_URL: usize = 2048;

/// Returns the picture at `url`, or `None` when it is not allowed, not there or not an image.
pub(super) fn load(url: &str) -> Option<Vec<u8>> {
    let bytes = if let Some(path) = file_path(url) {
        read_file(&path)
    } else if url.starts_with("https://") {
        download(url)
    } else {
        Err("only file and https URLs are read".to_string())
    };
    match bytes {
        Ok(bytes) if is_image(&bytes) => Some(bytes),
        Ok(_) => {
            tracing::debug!("album art is not a PNG, JPEG or WebP image");
            None
        }
        Err(error) => {
            tracing::debug!(%error, "album art not loaded");
            None
        }
    }
}

/// The path of a local `file://` URL (empty or `localhost` authority), percent-decoded.
fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.bytes();
    while let Some(byte) = input.next() {
        let byte = if byte == b'%' {
            let digit = |b: Option<u8>| char::from(b?).to_digit(16);
            (digit(input.next())? * 16 + digit(input.next())?) as u8
        } else {
            byte
        };
        if byte == 0 {
            return None;
        }
        bytes.push(byte);
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("picture is too large".into());
    }
    Ok(bytes)
}

fn read_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    // Non-blocking, so that a FIFO cannot hold the thread in `open`.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err("picture is too large".into());
    }
    read_bounded(file)
}

/// Whether `ip` is a public unicast address: not loopback, private, link-local or reserved.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            if s[0] == 0x2002 {
                // 6to4 carries an IPv4 address.
                let [a, b] = s[1].to_be_bytes();
                let [c, d] = s[2].to_be_bytes();
                return is_public(IpAddr::V4(Ipv4Addr::new(a, b, c, d)));
            }
            // Global unicast (2000::/3) without the documentation prefix.
            s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

/// The default resolver, keeping only public addresses. The connection is made to one of the
/// addresses returned here, so a name cannot resolve differently between check and use.
#[derive(Debug, Default)]
struct PublicResolver(DefaultResolver);

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut public = self.empty();
        for addr in self.0.resolve(uri, config, timeout)?.iter() {
            if is_public(addr.ip()) {
                public.push(*addr);
            }
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}

/// A proxy would resolve the name itself, out of reach of [`PublicResolver`], and connecting
/// directly would bypass it.
fn proxy_configured() -> bool {
    [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    if proxy_configured() {
        return Err("a proxy is configured; album art is not downloaded".into());
    }
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        .timeout_global(Some(TIMEOUT))
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build();
    let agent = ureq::Agent::with_parts(config, DefaultConnector::new(), PublicResolver::default());
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    if response.status().as_u16() != 200 {
        return Err(format!("HTTP status {}", response.status().as_u16()));
    }
    read_bounded(response.into_body().into_reader())
}

/// Whether `bytes` start like a format the renderer decodes.
fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    #[test]
    fn file_urls_are_decoded_and_other_forms_refused() {
        assert_eq!(
            file_path("file:///tmp/a%20b%C3%A9.png"),
            Some(PathBuf::from("/tmp/a b\u{e9}.png"))
        );
        assert_eq!(file_path("file://localhost/x"), Some(PathBuf::from("/x")));
        for refused in [
            "file://host/x",
            "file:/x",
            "/x",
            "file:///a%00",
            "file:///a%2",
        ] {
            assert_eq!(file_path(refused), None, "{refused}");
        }
    }

    #[test]
    fn only_bounded_regular_image_files_are_loaded() {
        let dir = std::env::temp_dir().join(format!("frame-art-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = |name: &str| format!("file://{}", dir.join(name).display());
        std::fs::write(dir.join("ok.png"), PNG).unwrap();
        std::fs::write(dir.join("text.png"), "not a picture").unwrap();
        let mut big = PNG.to_vec();
        big.resize(MAX_BYTES as usize + 1, 0);
        std::fs::write(dir.join("big.png"), big).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join("fifo"))
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(load(&url("ok.png")).as_deref(), Some(PNG));
        for name in ["text.png", "big.png", "fifo", "missing.png", ""] {
            assert_eq!(load(&url(name)), None, "{name}");
        }
        assert_eq!(load("file:///dev/zero"), None);
        assert_eq!(load("data:image/png;base64,iVBORw0KGgo="), None);
        assert_eq!(load("http://example.com/a.png"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_public_addresses_are_accepted() {
        for local in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::1",
            "64:ff9b::7f00:1",
            "ff02::1",
        ] {
            assert!(!is_public(local.parse().unwrap()), "{local}");
        }
        for public in ["1.1.1.1", "8.8.8.8", "2606:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn local_addresses_are_never_connected_to() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        for host in ["127.0.0.1", "localhost", "[::ffff:127.0.0.1]", "2130706433"] {
            assert_eq!(load(&format!("https://{host}:{port}/a.png")), None);
        }
        assert!(listener.accept().is_err(), "a connection was made");
    }
}
