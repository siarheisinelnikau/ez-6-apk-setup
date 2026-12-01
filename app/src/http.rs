//! HTTP over WinHTTP — the update mechanism. Ported from Desktop Radio.

use anyhow::{bail, Context, Result};
use std::{
    ffi::c_void,
    io::{self, Read},
    ptr::{null, null_mut},
};
use url::Url;
use windows_sys::Win32::Networking::WinHttp::*;

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

struct Handle(usize);

impl Handle {
    /// Takes ownership of a WinHTTP handle: from here it is closed once, by
    /// Drop, and never used afterwards.
    fn new(value: *mut c_void) -> Result<Self> {
        if value.is_null() {
            return Err(last_error().into());
        }
        Ok(Self(value as usize))
    }

    fn as_ptr(&self) -> *mut c_void {
        self.0 as *mut c_void
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned to us by a WinHTTP call and `Handle`
        // is its only owner, so closing it here cannot close it twice.
        unsafe {
            WinHttpCloseHandle(self.as_ptr());
        }
    }
}

pub struct Response {
    pub status: u32,
    request: Handle,
    _connect: Handle,
    _session: Handle,
}

impl Response {
    pub fn open(url: &Url, headers: &str, timeout_ms: i32) -> Result<Self> {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            bail!("Invalid URL");
        }
        let hostname = url.host_str().context("URL has no hostname")?;
        let host = wide(hostname);
        let port = url.port_or_known_default().context("URL has no port")?;
        let path = wide(&match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        });
        let proxy = match hostname {
            "127.0.0.1" | "localhost" | "[::1]" => WINHTTP_ACCESS_TYPE_NO_PROXY,
            _ => WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        };
        let session = Handle::new(unsafe {
            WinHttpOpen(
                wide(concat!("MazdaEZ6Installer/", env!("CARGO_PKG_VERSION"))).as_ptr(),
                proxy,
                null(),
                null(),
                0,
            )
        })?;
        check(unsafe {
            WinHttpSetTimeouts(
                session.as_ptr(),
                timeout_ms,
                timeout_ms,
                timeout_ms,
                timeout_ms,
            )
        })?;
        let connect =
            Handle::new(unsafe { WinHttpConnect(session.as_ptr(), host.as_ptr(), port, 0) })?;
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                connect.as_ptr(),
                null(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                if url.scheme() == "https" {
                    WINHTTP_FLAG_SECURE
                } else {
                    0
                },
            )
        })?;
        let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        check(unsafe {
            WinHttpSetOption(
                request.as_ptr(),
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&redirect_policy as *const u32).cast(),
                size_of_val(&redirect_policy) as u32,
            )
        })?;
        let headers = wide(headers);
        check(unsafe {
            WinHttpSendRequest(
                request.as_ptr(),
                headers.as_ptr(),
                (headers.len() - 1) as u32,
                null(),
                0,
                0,
                0,
            )
        })
        .with_context(|| format!("Send the request to {hostname}"))?;
        check(unsafe { WinHttpReceiveResponse(request.as_ptr(), null_mut()) })
            .with_context(|| format!("Read the answer from {hostname}"))?;
        let mut status = 0_u32;
        let mut bytes = 4;
        check(unsafe {
            WinHttpQueryHeaders(
                request.as_ptr(),
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut bytes,
                null_mut(),
            )
        })?;
        Ok(Self {
            status,
            request,
            _connect: connect,
            _session: session,
        })
    }

    pub fn redirect_location(&self) -> Result<String> {
        let mut value = [0_u16; 4096];
        let mut bytes = size_of_val(&value) as u32;
        check(unsafe {
            WinHttpQueryHeaders(
                self.request.as_ptr(),
                WINHTTP_QUERY_LOCATION,
                null(),
                value.as_mut_ptr().cast(),
                &mut bytes,
                null_mut(),
            )
        })
        .context("Read the release asset redirect")?;
        Ok(String::from_utf16_lossy(&value[..bytes as usize / 2])
            .trim_end_matches('\0')
            .to_owned())
    }

    pub fn collect(self, limit: u64) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        self.take(limit + 1).read_to_end(&mut body)?;
        if body.len() as u64 > limit {
            bail!("Response exceeded size limit");
        }
        Ok(body)
    }
}

impl Read for Response {
    fn read(&mut self, target: &mut [u8]) -> io::Result<usize> {
        if target.is_empty() {
            return Ok(0);
        }
        let mut count = 0;
        let length = target.len().min(16 * 1024) as u32;
        check(unsafe {
            WinHttpReadData(
                self.request.as_ptr(),
                target.as_mut_ptr().cast(),
                length,
                &mut count,
            )
        })?;
        Ok(count as usize)
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

/// The last error of the calling thread. WinHTTP codes are not in the system
/// message table, so `io::Error` alone would print "FormatMessageW() returned
/// error 317" in their place; the ones a user can act on are spelled out.
fn last_error() -> io::Error {
    let error = io::Error::last_os_error();
    match error.raw_os_error().and_then(winhttp_message) {
        Some(message) => io::Error::other(format!(
            "{message} (WinHTTP error {})",
            error.raw_os_error().unwrap_or_default()
        )),
        None => error,
    }
}

fn winhttp_message(code: i32) -> Option<&'static str> {
    Some(match u32::try_from(code).ok()? {
        ERROR_WINHTTP_TIMEOUT => "The server did not answer in time",
        ERROR_WINHTTP_NAME_NOT_RESOLVED => {
            "The server name could not be resolved; check the network connection"
        }
        ERROR_WINHTTP_CANNOT_CONNECT => "Could not connect to the server",
        ERROR_WINHTTP_CONNECTION_ERROR => "The connection to the server was reset",
        ERROR_WINHTTP_INVALID_SERVER_RESPONSE => "The server sent an invalid answer",
        ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_CHANNEL_ERROR => {
            "The secure connection failed (TLS certificate or protocol)"
        }
        ERROR_WINHTTP_AUTODETECTION_FAILED => "The proxy settings could not be detected",
        ERROR_WINHTTP_OPERATION_CANCELLED => "The request was cancelled",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_failures_read_as_words_not_as_a_failed_lookup() {
        assert_eq!(
            winhttp_message(12007),
            Some("The server name could not be resolved; check the network connection")
        );
        assert_eq!(
            winhttp_message(12002),
            Some("The server did not answer in time")
        );
        assert_eq!(winhttp_message(5), None);
        assert_eq!(winhttp_message(-1), None);
    }
}
