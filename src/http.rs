//! A minimal HTTP/1.1 server: connections, request parsing and response writing.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::routes::respond;

const TIMEOUT: Duration = Duration::from_secs(30);
/// For a whole response. All quotes are about 2 MB.
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: u64 = 64 * 1024;
// ponytail: one thread per connection, switch to an event loop if 512 open connections get tight
const MAX_CONNECTIONS: usize = 512;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub host: String,
    pub accepts_html: bool,
    pub if_none_match: String,
    pub body_len: u64,
    pub close: bool,
    pub http10: bool,
}

pub struct Response {
    pub status: &'static str,
    pub content_type: &'static str,
    /// Extra header lines, each terminated by CRLF.
    pub headers: String,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: &'static str, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        let headers = "ACCESS_CONTROL_ALLOW_CREDENTIALS: true\r\n".into();
        Response {
            status,
            content_type,
            headers,
            body: body.into(),
        }
    }

    /// A request that never reaches the routes, so it gets no application headers.
    fn protocol_error(status: &'static str) -> Self {
        let code = &status[..3];
        let reason = &status[4..];
        let body = format!(
            "<html>\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html;charset=ISO-8859-1\"/>\n\
             <title>Error {status}</title>\n</head>\n<body>\n<h2>HTTP ERROR {status}</h2>\n<table>\n\
             <tr><th>URI:</th><td>/badMessage</td></tr>\n<tr><th>STATUS:</th><td>{code}</td></tr>\n\
             <tr><th>MESSAGE:</th><td>{reason}</td></tr>\n</table>\n\n</body>\n</html>\n"
        );
        Response {
            status,
            content_type: "text/html;charset=iso-8859-1",
            headers: "Cache-Control: must-revalidate,no-cache,no-store\r\n".into(),
            body: body.into(),
        }
    }
}

pub fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let high = (bytes.next()? as char).to_digit(16)?;
            let low = (bytes.next()? as char).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

/// False for paths that are broken or climb above the root.
fn valid_path(path: &str) -> bool {
    let Some(path) = percent_decode(path) else {
        return false;
    };
    let mut depth = 0;
    for segment in path.split('/').skip(1) {
        depth += match segment {
            ".." => -1,
            "." | "" => 0,
            _ => 1,
        };
        if depth < 0 {
            return false;
        }
    }
    !path.contains(['\\', '\0'])
}

/// Parses a request head. Errors are the status to answer with.
fn parse(head: &[u8]) -> Result<Request, &'static str> {
    const BAD: &str = "400 Bad Request";
    let head = String::from_utf8_lossy(head);
    let mut lines = head.lines();
    let mut parts = lines.next().ok_or(BAD)?.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(BAD);
    };
    let http10 = match version {
        "HTTP/1.1" => false,
        "HTTP/1.0" => true,
        v if v.starts_with("HTTP/") => return Err("505 HTTP Version Not Supported"),
        _ => return Err(BAD),
    };

    // Absolute form: http://host/path
    let target = match target.split_once("://") {
        Some((scheme, rest)) if !scheme.contains(['/', '?']) => {
            rest.find('/').map_or("/", |i| &rest[i..])
        }
        _ => target,
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let printable = |s: &str| s.bytes().all(|b| b.is_ascii_graphic());
    if method.is_empty() || !path.starts_with('/') || !printable(target) || !valid_path(path) {
        return Err(BAD);
    }

    let mut req = Request {
        method: method.into(),
        path: path.into(),
        query: query.into(),
        host: String::new(),
        accepts_html: false,
        if_none_match: String::new(),
        body_len: 0,
        close: http10,
        http10,
    };
    let mut content_length = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        // A proxy may read a malformed header differently, and then disagree on where the
        // request ends (request smuggling).
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        if name.is_empty() || !name.bytes().all(token) || value.contains(['\r', '\0']) {
            return Err(BAD);
        }
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => req.host = value.into(),
            "accept" => req.accepts_html |= value.contains("text/html"),
            "if-none-match" => req.if_none_match = value.into(),
            "connection" => match value.to_ascii_lowercase().as_str() {
                "close" => req.close = true,
                "keep-alive" => req.close = false,
                _ => {}
            },
            "content-length" => {
                if !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(BAD);
                }
                let length = value.parse::<u64>().map_err(|_| BAD)?;
                if content_length
                    .replace(length)
                    .is_some_and(|other| other != length)
                {
                    return Err(BAD);
                }
            }
            // The body is never used: answer right away and drop the connection.
            "transfer-encoding" | "expect" => req.body_len = u64::MAX,
            _ => {}
        }
    }
    if (req.host.is_empty() && !http10) || !printable(&req.host) {
        return Err(BAD);
    }
    req.body_len = req.body_len.max(content_length.unwrap_or(0));
    req.close |= req.body_len > MAX_BODY;
    Ok(req)
}

/// Reads one chunk, giving up once the deadline has passed.
fn read_more(stream: &mut TcpStream, buffer: &mut Vec<u8>, deadline: Instant) -> io::Result<()> {
    stream.set_read_timeout(Some(time_left(deadline)?))?;
    let mut chunk = [0; 4096];
    match stream.read(&mut chunk)? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        n => {
            buffer.extend_from_slice(&chunk[..n]);
            Ok(())
        }
    }
}

fn head_end(buffer: &[u8]) -> Option<usize> {
    let mut line_start = 0;
    for (i, _) in buffer.iter().enumerate().filter(|(_, b)| **b == b'\n') {
        if matches!(&buffer[line_start..i], b"" | b"\r") {
            return Some(i + 1);
        }
        line_start = i + 1;
    }
    None
}

fn send(stream: &mut TcpStream, res: &Response, body: bool, connection: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nDate: {}\r\nContent-Type: {}\r\n{}Content-Length: {}\r\n{connection}\r\n",
        res.status,
        http_date(SystemTime::now()),
        res.content_type,
        res.headers,
        res.body.len(),
    );
    let deadline = Instant::now() + SEND_TIMEOUT;
    write_until(stream, head.as_bytes(), deadline)?;
    write_until(stream, if body { &res.body } else { &[] }, deadline)
}

/// Like `write_all`, but slow readers cannot extend the deadline.
fn write_until(stream: &mut TcpStream, mut data: &[u8], deadline: Instant) -> io::Result<()> {
    while !data.is_empty() {
        stream.set_write_timeout(Some(time_left(deadline)?))?;
        // The kernel restarts the timeout on progress within one call, so keep the calls small.
        match stream.write(&data[..data.len().min(64 * 1024)])? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => data = &data[n..],
        }
    }
    Ok(())
}

fn time_left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        Ok(left)
    }
}

/// Closes without a reset, which could destroy the response while the client is still sending.
fn close(mut stream: TcpStream) -> io::Result<()> {
    stream.shutdown(Shutdown::Write)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut rest = Vec::new();
    while rest.len() < MAX_BODY as usize {
        read_more(&mut stream, &mut rest, deadline)?;
    }
    Ok(())
}

fn handle(mut stream: TcpStream) -> io::Result<()> {
    let ip = stream.peer_addr()?.ip().to_canonical();
    stream.set_nodelay(true)?;
    let mut buffer = Vec::new();
    loop {
        let deadline = Instant::now() + TIMEOUT;
        let end = loop {
            match head_end(&buffer) {
                Some(end) if end <= MAX_HEAD => break Some(end),
                None if buffer.len() <= MAX_HEAD => {
                    read_more(&mut stream, &mut buffer, deadline)?;
                }
                _ => break None,
            }
        };
        let parsed = match end {
            Some(end) => parse(&buffer[..end]),
            None if !buffer[..MAX_HEAD].contains(&b'\n') => Err("414 URI Too Long"),
            None => Err("431 Request Header Fields Too Large"),
        };
        let req = match parsed {
            Ok(req) => req,
            Err(status) => {
                let response = Response::protocol_error(status);
                send(&mut stream, &response, true, "Connection: close\r\n")?;
                return close(stream);
            }
        };

        // Skip a small body so the next request on this connection starts in the right place.
        buffer.drain(..end.unwrap_or(0));
        if !req.close {
            let body_len = req.body_len as usize;
            while buffer.len() < body_len {
                read_more(&mut stream, &mut buffer, deadline)?;
            }
            buffer.drain(..body_len);
        }

        // Ignore a closed stdout: logging must not take the service down.
        let _ = writeln!(
            io::stdout(),
            "Client: {ip} Status: 200 OK Path: http://{}{}{}{}",
            req.host,
            req.path,
            if req.query.is_empty() { "" } else { "?" },
            req.query,
        );

        let connection = match (req.close, req.http10) {
            (true, _) => "Connection: close\r\n",
            (false, true) => "Connection: keep-alive\r\n",
            (false, false) => "",
        };
        send(
            &mut stream,
            &respond(&req),
            req.method != "HEAD",
            connection,
        )?;
        if req.close {
            return close(stream);
        }
    }
}

/// Formats e.g. `Sat, 26 Dec 2026 13:52:27 GMT`.
fn http_date(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86400;
    // Civil-from-days, with years starting in March so leap days come last.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let year = yoe + era * 400 + u64::from(mp >= 10);
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days % 7) as usize];
    let month = [
        "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan", "Feb",
    ][mp as usize];
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    format!("{weekday}, {day:02} {month} {year} {h:02}:{m:02}:{s:02} GMT")
}

pub fn serve(listener: &TcpListener) {
    let open = Arc::new(());
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Typically out of file descriptors: wait for connections to finish.
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        if Arc::strong_count(&open) > MAX_CONNECTIONS {
            continue;
        }
        let guard = Arc::clone(&open);
        // Errors only concern this one connection, usually a client that went away.
        let _ = thread::Builder::new().spawn(move || {
            let _guard = guard;
            let _ = handle(stream);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let at = |secs| http_date(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(at(951_827_696), "Tue, 29 Feb 2000 12:34:56 GMT");
        assert_eq!(at(1_798_293_147), "Sat, 26 Dec 2026 13:52:27 GMT");
    }
}
