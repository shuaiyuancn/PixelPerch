//! Connected Wi-Fi network name for the dock's network button.

use windows::Networking::Connectivity::NetworkInformation;

/// The connected Wi-Fi network name, if any.
pub fn wifi_name() -> Option<String> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    if !p.IsWlanConnectionProfile().ok()? {
        return None;
    }
    p.ProfileName().ok().map(|s| s.to_string_lossy()).filter(|s| !s.is_empty())
}
