//! One-request HTTP/1.x framing for the explicitly selected legacy LAN peer.
use crate::LanError;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(crate) struct Response {
    pub status: u16,
    pub length: u64,
    pub headers: BTreeMap<String, String>,
    pub body: Body,
}
pub(crate) struct Body {
    connection: TcpStream,
    remaining: u64,
    deadline: Instant,
}
impl Read for Body {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || output.is_empty() {
            return Ok(0);
        }
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "Peer read deadline"))?;
        self.connection.set_read_timeout(Some(remaining))?;
        let size = self.remaining.min(output.len() as u64) as usize;
        let read = self.connection.read(&mut output[..size])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Truncated peer response",
            ));
        }
        self.remaining -= read as u64;
        Ok(read)
    }
}
pub(crate) fn request(
    address: SocketAddr,
    authority: &str,
    timeout: Duration,
    method: &str,
    path: &str,
    body: &[u8],
    headers: &[(&str, &str)],
    limit: u64,
) -> Result<Response, LanError> {
    if !matches!(method, "GET" | "POST")
        || !path.starts_with('/')
        || path.len() > 4096
        || !path.is_ascii()
        || path.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(LanError::InvalidResponse);
    }
    let deadline = Instant::now() + timeout;
    let mut connection =
        TcpStream::connect_timeout(&address, timeout).map_err(|_| LanError::Network)?;
    connection
        .set_write_timeout(Some(timeout))
        .map_err(|_| LanError::Network)?;
    let mut header = Zeroizing::new(format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    ));
    for (name, value) in headers {
        if !matches!(*name, "X-Marvin-Token" | "X-Marvin-Automatic-Sync")
            || !value.is_ascii()
            || value.bytes().any(|b| b.is_ascii_control())
        {
            return Err(LanError::InvalidResponse);
        }
        header.push_str(name);
        header.push_str(": ");
        header.push_str(value);
        header.push_str("\r\n");
    }
    header.push_str("\r\n");
    connection
        .write_all(header.as_bytes())
        .and_then(|_| connection.write_all(body))
        .map_err(|_| LanError::Network)?;
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= 16 * 1024 {
            return Err(LanError::InvalidResponse);
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
            .ok_or(LanError::Timeout)?;
        connection
            .set_read_timeout(Some(remaining))
            .map_err(|_| LanError::Network)?;
        let mut byte = [0];
        connection
            .read_exact(&mut byte)
            .map_err(|_| LanError::Network)?;
        bytes.push(byte[0]);
    }
    let header = std::str::from_utf8(&bytes).map_err(|_| LanError::InvalidResponse)?;
    let mut lines = header.split("\r\n");
    let mut status = lines
        .next()
        .ok_or(LanError::InvalidResponse)?
        .split_whitespace();
    if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(LanError::InvalidResponse);
    }
    let status = status
        .next()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|v| (100..=599).contains(v))
        .ok_or(LanError::InvalidResponse)?;
    let mut fields = BTreeMap::new();
    for line in lines.filter(|v| !v.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(LanError::InvalidResponse)?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.chars().any(|c| c.is_control() && c != '\t')
        {
            return Err(LanError::InvalidResponse);
        }
        if fields
            .insert(name.to_ascii_lowercase(), value.trim().to_owned())
            .is_some()
        {
            return Err(LanError::InvalidResponse);
        }
    }
    if fields.contains_key("transfer-encoding") {
        return Err(LanError::InvalidResponse);
    }
    let length = fields
        .get("content-length")
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&v| v <= limit)
        .ok_or(LanError::InvalidResponse)?;
    Ok(Response {
        status,
        length,
        headers: fields,
        body: Body {
            connection,
            remaining: length,
            deadline,
        },
    })
}
