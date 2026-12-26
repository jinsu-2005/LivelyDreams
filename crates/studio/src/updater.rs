use serde::Deserialize;
use studio_core::APP_VERSION;
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub published_date: String,
    #[allow(dead_code)]
    pub body_summary: String,
    pub html_url: String,
    #[allow(dead_code)]
    pub asset_size_mb: f32,
    pub is_newer: bool,
}

#[derive(Deserialize)]
struct GhAsset {
    size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Studio-only GitHub Releases check via built-in WinHTTP (zero TLS crate bloat, zero background engine overhead).
pub fn check_github_release(repo: &str, include_prereleases: bool) -> Result<ReleaseInfo, String> {
    let repo_clean = repo
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("github.com/")
        .trim_matches('/');
    if !repo_clean.contains('/') {
        return Err("Invalid repository format (expected owner/repo)".into());
    }

    let path = if include_prereleases {
        format!("/repos/{repo_clean}/releases?per_page=1")
    } else {
        format!("/repos/{repo_clean}/releases/latest")
    };

    let (status, body) = winhttp_get_json("api.github.com", &path)?;
    if status == 404 {
        return Err(format!("No published releases at github.com/{repo_clean}"));
    }
    if status != 200 {
        return Err(format!("GitHub API HTTP {status}"));
    }

    let rel: GhRelease = if include_prereleases {
        let list: Vec<GhRelease> =
            serde_json::from_str(&body).map_err(|e| format!("Parse error: {e}"))?;
        list.into_iter().next().ok_or_else(|| "No releases found".to_string())?
    } else {
        serde_json::from_str(&body).map_err(|e| format!("Parse error: {e}"))?
    };

    let size_bytes = rel.assets.first().map(|a| a.size).unwrap_or(0);
    let date = rel.published_at.split('T').next().unwrap_or("").to_string();
    let summary = rel
        .body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");

    let is_newer = is_semver_newer(&rel.tag_name, APP_VERSION);
    let _ = rel.prerelease;

    Ok(ReleaseInfo {
        tag_name: rel.tag_name,
        published_date: date,
        body_summary: if summary.is_empty() {
            "See release notes on GitHub.".into()
        } else {
            summary
        },
        html_url: rel.html_url,
        asset_size_mb: size_bytes as f32 / (1024.0 * 1024.0),
        is_newer,
    })
}

pub fn is_semver_newer(remote_tag: &str, current: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let core = s.trim().trim_start_matches('v').split('-').next().unwrap_or("");
        let mut parts = core.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(remote_tag) > parse(current)
}

fn winhttp_get_json(host: &str, path: &str) -> Result<(u32, String), String> {
    let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let headers_w: Vec<u16> = "Accept: application/vnd.github+json\r\n"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let session = WinHttpOpen(
            w!("LivelyDreams-Updater/0.1"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".into());
        }

        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".into());
        }

        let req = WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".into());
        }

        let result = (|| -> Result<(u32, String), String> {
            WinHttpSendRequest(
                req,
                Some(&headers_w[..headers_w.len() - 1]),
                None,
                0,
                0,
                0,
            )
            .map_err(|e| format!("Network request failed: {e}"))?;

            WinHttpReceiveResponse(req, std::ptr::null_mut())
                .map_err(|e| format!("Receive response failed: {e}"))?;

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut _),
                &mut status_len,
                std::ptr::null_mut(),
            );

            let mut bytes = Vec::new();
            loop {
                let mut avail = 0u32;
                WinHttpQueryDataAvailable(req, &mut avail)
                    .map_err(|e| format!("QueryDataAvailable failed: {e}"))?;
                if avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read = 0u32;
                WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read)
                    .map_err(|e| format!("ReadData failed: {e}"))?;
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..read as usize]);
                if bytes.len() > 512 * 1024 {
                    break;
                }
            }

            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok((status, text))
        })();

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_semver_newer("v0.2.0", "0.1.0"));
        assert!(is_semver_newer("1.0.0", "0.9.9"));
        assert!(!is_semver_newer("v0.1.0", "0.1.0"));
        assert!(!is_semver_newer("v0.0.9", "0.1.0"));
    }
}
