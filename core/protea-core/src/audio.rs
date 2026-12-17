//! Audio volume model for PipeWire (`wpctl`). Parses `wpctl get-volume`
//! and builds `wpctl` argument lists; runs nothing itself. Volume control
//! runs as the signed-in user, so it does not need the broker.

pub const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
/// Above 100% PipeWire amplifies; Protea allows a little headroom only.
pub const MAX_PERCENT: u8 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// 0..=MAX_PERCENT.
    pub percent: u8,
    pub muted: bool,
}

/// Parses `Volume: 0.40` or `Volume: 0.40 [MUTED]`.
pub fn parse_volume(output: &str) -> Option<Volume> {
    let rest = output.trim().strip_prefix("Volume:")?.trim();
    let mut parts = rest.split_whitespace();
    let level: f64 = parts.next()?.parse().ok()?;
    if !level.is_finite() || level < 0.0 {
        return None;
    }
    let percent = (level * 100.0).round().min(MAX_PERCENT as f64) as u8;
    let muted = parts.any(|p| p == "[MUTED]");
    Some(Volume { percent, muted })
}

pub fn set_volume_args(percent: u8) -> Vec<String> {
    let percent = percent.min(MAX_PERCENT);
    vec![
        "set-volume".to_string(),
        DEFAULT_SINK.to_string(),
        format!("{}.{:02}", percent / 100, percent % 100),
    ]
}

pub fn set_mute_args(muted: bool) -> Vec<String> {
    vec![
        "set-mute".to_string(),
        DEFAULT_SINK.to_string(),
        if muted { "1" } else { "0" }.to_string(),
    ]
}

/// Icon name for the tray.
pub fn icon_name(volume: Volume) -> &'static str {
    match (volume.muted, volume.percent) {
        (true, _) | (false, 0) => "audio-volume-muted-symbolic",
        (false, 1..=33) => "audio-volume-low-symbolic",
        (false, 34..=66) => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_output() {
        assert_eq!(
            parse_volume("Volume: 0.40\n"),
            Some(Volume {
                percent: 40,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 1.00 [MUTED]"),
            Some(Volume {
                percent: 100,
                muted: true
            })
        );
        assert_eq!(parse_volume("Volume: 3.50").unwrap().percent, MAX_PERCENT);
        assert_eq!(parse_volume("nonsense"), None);
        assert_eq!(parse_volume("Volume: -1"), None);
    }

    #[test]
    fn builds_args() {
        assert_eq!(set_volume_args(40), ["set-volume", DEFAULT_SINK, "0.40"]);
        assert_eq!(set_volume_args(250)[2], "1.20");
        assert_eq!(set_volume_args(5)[2], "0.05");
        assert_eq!(set_mute_args(true)[2], "1");
    }

    #[test]
    fn icons() {
        assert_eq!(
            icon_name(Volume {
                percent: 0,
                muted: false
            }),
            "audio-volume-muted-symbolic"
        );
        assert_eq!(
            icon_name(Volume {
                percent: 50,
                muted: false
            }),
            "audio-volume-medium-symbolic"
        );
        assert_eq!(
            icon_name(Volume {
                percent: 90,
                muted: true
            }),
            "audio-volume-muted-symbolic"
        );
    }
}
