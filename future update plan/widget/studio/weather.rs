use studio_core::WeatherInfo;
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE,
};

/// Lightweight Studio-only local or custom-city weather lookup (zero extra crates, WinHTTP only).
pub fn fetch_local_weather(city_override: &str) -> Option<WeatherInfo> {
    let trimmed = city_override.trim();
    let (lat, lon, city) = if !trimmed.is_empty() {
        let enc: String = trimmed
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
                b' ' => "%20".to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        let geo_path = format!("/v1/search?name={enc}&count=1&format=json");
        let geo_raw = winhttp_get("geocoding-api.open-meteo.com", &geo_path, true)?;
        let geo: serde_json::Value = serde_json::from_str(&geo_raw).ok()?;
        let first = geo.get("results")?.as_array()?.first()?;
        let lat = first.get("latitude")?.as_f64()?;
        let lon = first.get("longitude")?.as_f64()?;
        let name = first
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(trimmed)
            .to_string();
        (lat, lon, name)
    } else {
        // Auto-detect approximate city + coordinates via ipwho.is (HTTPS, no key required)
        let geo_raw = winhttp_get("ipwho.is", "/", true)?;
        let geo: serde_json::Value = serde_json::from_str(&geo_raw).ok()?;
        if !geo.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
            return None;
        }
        let lat = geo.get("latitude")?.as_f64()?;
        let lon = geo.get("longitude")?.as_f64()?;
        let city = geo
            .get("city")
            .and_then(|v| v.as_str())
            .unwrap_or("Local")
            .to_string();
        (lat, lon, city)
    };

    // 2. Current conditions via Open-Meteo (HTTPS, open-source, no key)
    let path = format!(
        "/v1/forecast?latitude={lat:.3}&longitude={lon:.3}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day"
    );
    let wx_raw = winhttp_get("api.open-meteo.com", &path, true)?;
    let wx: serde_json::Value = serde_json::from_str(&wx_raw).ok()?;
    let cur = wx.get("current")?;

    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    Some(WeatherInfo {
        city,
        temp_c: cur.get("temperature_2m")?.as_f64()? as f32,
        feels_c: cur
            .get("apparent_temperature")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32,
        humidity: cur
            .get("relative_humidity_2m")
            .and_then(|v| v.as_u64())
            .unwrap_or(50)
            .min(100) as u8,
        code: cur
            .get("weather_code")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u16,
        is_day: cur.get("is_day").and_then(|v| v.as_u64()).unwrap_or(1) != 0,
        updated_unix: now_unix,
    })
}

fn winhttp_get(host: &str, path: &str, https: bool) -> Option<String> {
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let session = WinHttpOpen(
            w!("LivelyDreams/0.1"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return None;
        }
        let port = if https { 443 } else { 80 };
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return None;
        }
        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let req = WinHttpOpenRequest(
            conn,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return None;
        }

        let mut body = Vec::new();
        if WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok()
        {
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = avail.min(16384) as usize;
                let mut chunk = vec![0u8; to_read];
                let mut read = 0u32;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, to_read as u32, &mut read)
                    .is_err()
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 128 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        if body.is_empty() {
            None
        } else {
            String::from_utf8(body).ok()
        }
    }
}
