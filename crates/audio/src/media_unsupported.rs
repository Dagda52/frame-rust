//! Live OS media monitoring is not implemented on this platform.

pub use crate::media_types::{
    MediaMetadataSnapshot, MediaPlaybackState, MediaSourceFilter, MediaTransportCommand,
};

#[derive(Debug)]
pub enum SmtcMediaMonitor {}

impl SmtcMediaMonitor {
    pub fn start() -> Result<Self, String> {
        Self::start_with_options(MediaSourceFilter::All, false, false)
    }

    pub fn start_with_options(
        _source_filter: MediaSourceFilter,
        _fetch_artwork: bool,
        _exclude_browsers: bool,
    ) -> Result<Self, String> {
        Err("live media metadata monitoring is unsupported on this platform".into())
    }

    pub fn send_transport(&self, _cmd: MediaTransportCommand) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_monitor_is_unsupported() {
        assert!(
            SmtcMediaMonitor::start()
                .unwrap_err()
                .contains("unsupported")
        );
    }
}
