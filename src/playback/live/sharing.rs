//! An owner hint, never a playback decision. Persist only the last time, not
//! a second copy of anyone's addresses or titles.
use super::{App, GRACE, Row, SHORT_LOOK};
use std::net::{IpAddr, SocketAddr};

fn public(raw: &str) -> Option<IpAddr> {
    let raw = raw.trim();
    let ip = raw.parse::<SocketAddr>().map(|s| s.ip()).or_else(|_| raw.trim_matches(['[', ']']).parse::<IpAddr>()).ok()?.to_canonical();
    let usable = match ip {
        IpAddr::V4(v) => {
            !v.is_private() && !v.is_link_local() && !v.is_loopback() && !matches!(v.octets(), [0 | 224..=255, ..] | [100, 64..=127, ..])
        }
        IpAddr::V6(v) => v.segments()[0] & 0xe000 == 0x2000,
    };
    usable.then_some(ip)
}

/// Called at the same cadence as history writes, outside the transfer lock.
pub(super) fn observe(app: &App, row: &Row, now: i64) {
    let Some(address) = public(&row.address) else { return };
    let simultaneous = app.playback.live.lock().sessions.values().any(|other| {
        other.row.person_id == row.person_id
            && other.bytes >= SHORT_LOOK
            && now - other.active < GRACE
            && other.paused(now) == Some(false)
            && public(&other.row.address).is_some_and(|a| a != address)
    });
    if !simultaneous {
        return;
    }
    let at = now / 1000;
    let key = format!("sharing:{}", row.person_id);
    if app
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE CAST(value AS INTEGER)<=?3",
                rusqlite::params![key, at.to_string(), at - 60],
            )
        })
        .is_err()
    {
        tracing::warn!("could not save the simultaneous playback notice");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_different_public_addresses_count() {
        for raw in ["127.0.0.1", "10.0.1.1", "::1", "fc00::2", "::ffff:192.168.1.1", "169.254.0.1", "100.127.1.1", "bad"] {
            assert!(public(raw).is_none());
        }
        assert!(public("192.0.2.1").is_some());
        assert_eq!(public("192.0.2.1:1234"), public("::ffff:192.0.2.1"));
    }
}
