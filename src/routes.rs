//! Maps requests to responses.

use std::cmp::Ordering;

use crate::http::{Request, Response, percent_decode};
use crate::quotes::{self, Filter, Quote};

const JSON: &str = "application/json";
const HTML: &str = "text/html;charset=utf-8";

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "/" => (HTML, include_bytes!("../public/index.html")),
        "/index.css" => (
            "text/css;charset=utf-8",
            include_bytes!("../public/index.css"),
        ),
        "/index.js" => (
            "text/javascript;charset=utf-8",
            include_bytes!("../public/index.js"),
        ),
        "/openapi.json" => (JSON, include_bytes!("../public/openapi.json")),
        "/logo.svg" => ("image/svg+xml", include_bytes!("../public/logo.svg")),
        "/favicon.ico" => (
            "image/vnd.microsoft.icon;charset=utf-8",
            include_bytes!("../public/favicon.ico"),
        ),
        _ => return None,
    })
}

/// Most quotes in one response, so that parallel requests cannot use up the memory.
const MAX_COUNT: usize = 100;

type Params = Vec<(String, String)>;

/// Decodes a query string. Pairs with broken percent-encoding are ignored.
fn params(query: &str) -> Params {
    let decode = |text: &str| percent_decode(&text.replace('+', " "));
    query
        .split('&')
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(name)?, decode(value)?))
        })
        .collect()
}

fn all<'a>(params: &'a Params, name: &str) -> impl Iterator<Item = &'a str> {
    params
        .iter()
        .filter(move |(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

/// 5 without a `count`, `None` if it is not an integer.
fn parse_count(params: &Params) -> Option<i32> {
    all(params, "count")
        .next()
        .map_or(Some(5), |count| count.parse().ok())
}

/// A non-negative number, or `None` if it is missing or empty. Errors are messages for the client.
fn number(params: &Params, name: &str) -> Result<Option<usize>, String> {
    match all(params, name).next() {
        None | Some("") => Ok(None),
        Some(value) => value
            .parse()
            .map(Some)
            .map_err(|_| format!("{name} must be a non-negative integer")),
    }
}

fn filter(params: &Params) -> Result<Filter, String> {
    let folded = |text: &str| quotes::list(text).map(quotes::fold).collect::<Vec<_>>();
    Ok(Filter {
        words: all(params, "q")
            .flat_map(str::split_whitespace)
            .map(quotes::fold)
            .collect(),
        authors: all(params, "author").flat_map(folded).collect(),
        tags: all(params, "tag")
            .map(folded)
            .filter(|group| !group.is_empty())
            .collect(),
        min_length: number(params, "minLength")?.unwrap_or(0),
        max_length: number(params, "maxLength")?,
    })
}

/// One page of search results.
fn search(params: &Params) -> Result<String, String> {
    let limit = number(params, "limit")?.unwrap_or(20);
    if limit > MAX_COUNT {
        return Err(format!("limit must be at most {MAX_COUNT}"));
    }
    let offset = number(params, "offset")?.unwrap_or(0);
    let compare: fn(&Quote, &Quote) -> Ordering = match all(params, "sort").next() {
        None | Some("") => |_, _| Ordering::Equal,
        Some("author") => |a, b| a.slug.cmp(b.slug),
        Some("length") => |a, b| a.length.cmp(&b.length),
        Some("dateadded") => |a, b| a.added.cmp(b.added),
        Some(_) => return Err("sort must be author, length or dateadded".into()),
    };
    let descending = match all(params, "order").next() {
        None | Some("" | "asc") => false,
        Some("desc") => true,
        Some(_) => return Err("order must be asc or desc".into()),
    };

    let mut found = filter(params)?.apply();
    found.sort_by(|a, b| {
        if descending {
            compare(b, a)
        } else {
            compare(a, b)
        }
    });
    let total = found.len();
    let start = offset.min(total);
    let end = start + limit.min(total - start);
    let page = quotes::json_array(&found[start..end]);
    Ok(format!(
        r#"{{"total":{total},"limit":{limit},"offset":{offset},"quotes":{page}}}"#
    ))
}

fn error(req: &Request, status: &'static str, title: &str, kind: &str, details: &str) -> Response {
    if req.accepts_html {
        return Response::new(status, HTML, title);
    }
    let code = &status[..3];
    let body = format!(
        "{{\n    \"title\": \"{title}\",\n    \"status\": {code},\n    \
         \"type\": \"https://javalin.io/documentation#{kind}\",\n    \"details\": {{{details}}}\n}}"
    );
    Response::new(status, JSON, body)
}

fn method_not_allowed(req: &Request) -> Response {
    let mut response = error(
        req,
        "405 Method Not Allowed",
        "Method Not Allowed",
        "methodnotallowedresponse",
        r#""availableMethods":"GET""#,
    );
    if req.accepts_html {
        response.body = "Method Not Allowed\n\nAvailable methods:\nGET\n".into();
    }
    response.headers += "Allow: GET\r\n";
    response
}

fn random(req: &Request, params: &Params) -> Response {
    let Some(count) = parse_count(params) else {
        // Existing clients get a 500 here, not a 400.
        return error(
            req,
            "500 Server Error",
            "Server Error",
            "internalservererrorresponse",
            "",
        );
    };
    let picked = filter(params)
        .map(|f| quotes::json_array(&quotes::pick(f.apply(), count.min(MAX_COUNT as i32))));
    json_or_bad_request(req, picked)
}

fn json_or_bad_request(req: &Request, result: Result<String, String>) -> Response {
    match result {
        Ok(json) => Response::new("200 OK", JSON, json),
        Err(message) => error(req, "400 Bad Request", &message, "badrequestresponse", ""),
    }
}

fn redirect() -> Response {
    let mut response = Response::new("302 Found", JSON, "Redirected");
    response.headers += "Location: /\r\n";
    response
}

pub fn respond(req: &Request) -> Response {
    let get = req.method == "GET";
    let head = req.method == "HEAD";
    let path = match req.path.as_str() {
        "/" => "/",
        path => path.strip_suffix('/').unwrap_or(path),
    };

    let mut response = if req.path == "/index.html" && (get || head) {
        // The page used to live here.
        redirect()
    } else if let Some((content_type, body)) = asset(&req.path)
        && (get || head)
    {
        let mut response = Response::new("200 OK", content_type, body);
        response.headers += "Cache-Control: max-age=0\r\n";
        response.headers += &format!("ETag: W/\"{}\"\r\n", adler32(body));
        response
    } else if !matches!(path, "/" | "/random" | "/quotes" | "/authors" | "/tags") {
        Response::new(
            "404 Not Found",
            if req.accepts_html { HTML } else { JSON },
            "404",
        )
    } else if head {
        Response::new("200 OK", JSON, "")
    } else if !get {
        method_not_allowed(req)
    } else {
        let params = params(&req.query);
        match path {
            "/" => redirect(),
            "/random" => random(req, &params),
            "/quotes" => json_or_bad_request(req, search(&params)),
            "/authors" => Response::new("200 OK", JSON, quotes::authors_json()),
            _ => Response::new("200 OK", JSON, quotes::tags_json()),
        }
    };

    if get && !response.headers.contains("ETag: ") {
        response.headers += &format!("ETag: {}\r\n", adler32(&response.body));
    }
    if response.status == "200 OK"
        && !req.if_none_match.is_empty()
        && response
            .headers
            .contains(&format!("ETag: {}\r\n", req.if_none_match))
    {
        response.status = "304 Not Modified";
        response.body.clear();
    }
    response
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1, 0);
    // The longest run of bytes that cannot overflow before the modulo.
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    #[test]
    fn count_parsing() {
        for (query, expected) in [
            ("", Some(5)),
            ("Count=1", Some(5)),
            ("count=%zz", Some(5)),
            ("a=b&count=7&count=8", Some(7)),
            ("count=%31", Some(1)),
            ("count=%2B1", Some(1)),
            ("count=-3", Some(-3)),
            ("count=+1", None),
            ("count", None),
            ("count=", None),
            ("count=abc", None),
            ("count=2147483648", None),
        ] {
            assert_eq!(parse_count(&params(query)), expected, "{query}");
        }
    }

    #[test]
    fn searching() {
        let get = |query: &str| search(&params(query));
        let page = get("author=einstein&sort=length&order=desc&limit=2&offset=1").unwrap();
        assert_eq!(page.matches(r#""authorSlug":"albert-einstein""#).count(), 2);
        assert!(page.contains(r#""limit":2,"offset":1,"quotes":[{"#));
        let nothing = r#"{"total":0,"limit":20,"offset":0,"quotes":[]}"#;
        assert_eq!(get("q=love+zzzz").unwrap(), nothing);
        // Empty values, as sent by HTML forms, do not filter.
        assert_eq!(
            get("q=&author=&tag=&minLength=&sort=").unwrap(),
            get("").unwrap()
        );
        for query in [
            "limit=101",
            "limit=x",
            "offset=-1",
            "sort=x",
            "order=x",
            "minLength=x",
        ] {
            assert!(get(query).is_err(), "{query}");
        }
    }

    #[test]
    fn spec_covers_every_route() {
        let spec = include_str!("../public/openapi.json");
        for path in ["/random", "/quotes", "/authors", "/tags"] {
            assert!(spec.contains(&format!("\"{path}\": {{")), "{path}");
        }
    }

    #[test]
    fn http() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || crate::http::serve(&listener));
        let _idle = TcpStream::connect(addr).unwrap();
        let send = |raw: &str| {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(raw.as_bytes()).unwrap();
            let mut out = Vec::new();
            stream.read_to_end(&mut out).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };
        let request = |line: &str| {
            send(&format!(
                "{line} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
            ))
        };

        for (line, status, body) in [
            ("GET /random?count=0", "200 OK", "[]"),
            ("GET /random/?count=0", "200 OK", "[]"),
            ("GET http://a/random?count=0", "200 OK", "[]"),
            ("GET /", "200 OK", include_str!("../public/index.html")),
            ("GET /index.html", "302 Found", "Redirected"),
            (
                "GET /quotes?q=zzzz",
                "200 OK",
                r#"{"total":0,"limit":20,"offset":0,"quotes":[]}"#,
            ),
            ("GET /random?q=zzzz", "200 OK", "[]"),
            ("GET /nope", "404 Not Found", "404"),
            ("POST /index.html", "404 Not Found", "404"),
            ("HEAD /random", "200 OK", ""),
            ("HEAD /", "200 OK", ""),
            ("HEAD /index.html", "302 Found", ""),
            ("GET /a/../x", "404 Not Found", "404"),
        ] {
            let response = request(line);
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}\r\n")),
                "{line}: {response}"
            );
            assert_eq!(response.split_once("\r\n\r\n").unwrap().1, body, "{line}");
        }
        assert!(request("GET /random?count=0").contains("\r\nETag: 18153657\r\n"));
        let capped = request("GET /random?count=100000");
        assert_eq!(capped.matches(r#""authorSlug":"#).count(), MAX_COUNT);
        assert!(request("GET /random?count=x").starts_with("HTTP/1.1 500 Server Error\r\n"));
        assert!(request("POST /random").contains("\r\nAllow: GET\r\n"));
        for line in [
            "GET /../x",
            "GET /%2e%2e/x",
            "GET /%zz",
            "GET /%00",
            "GET x",
            "GET",
            "G E T /",
        ] {
            assert!(request(line).starts_with("HTTP/1.1 400 "), "{line}");
        }
        assert!(send("GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 400 "));
        let long = "a".repeat(9000);
        assert!(request(&format!("GET /{long}")).starts_with("HTTP/1.1 414 "));
        assert!(
            request(&format!("GET / HTTP/1.1\r\nX: {long}\r\nY:")).starts_with("HTTP/1.1 431 ")
        );

        for header in [
            "Content-Length : 3",
            " Content-Length: 3",
            "X: a\rContent-Length: 3",
            "Transfer-Encoding : chunked",
            "Content-Length: +3",
        ] {
            let response = send(&format!(
                "POST /random HTTP/1.1\r\nHost: a\r\n{header}\r\n\r\nabc"
            ));
            assert!(response.starts_with("HTTP/1.1 400 "), "{header:?}");
        }

        assert!(send("GET / HTTP/2.0\r\n\r\n").starts_with("HTTP/1.1 505 "));
        let conflicting = "GET / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\nX:";
        assert!(request(conflicting).starts_with("HTTP/1.1 400 "));

        // Whole responses, as the Java version sent them.
        let etag = adler32(include_bytes!("../public/index.css"));
        let common = "ACCESS_CONTROL_ALLOW_CREDENTIALS: true";
        let css = format!(
            "Content-Type: text/css;charset=utf-8\n{common}\nCache-Control: max-age=0\nETag: W/\"{etag}\"\n\
             Content-Length:"
        );
        let css_length = include_bytes!("../public/index.css").len();
        for (raw, expected) in [
            (
                "GET /random?count=x HTTP/1.1\nHost: a\nConnection: close\n\n".to_string(),
                format!(
                    "HTTP/1.1 500 Server Error\nContent-Type: application/json\n{common}\nETag: 1990536794\n\
                     Content-Length: 145\nConnection: close\n\n{{\n    \"title\": \"Server Error\",\n    \
                     \"status\": 500,\n    \
                     \"type\": \"https://javalin.io/documentation#internalservererrorresponse\",\n    \
                     \"details\": {{}}\n}}"
                ),
            ),
            (
                "POST / HTTP/1.1\nHost: a\nAccept: text/html\nTransfer-Encoding: chunked\n\n0\n\n"
                    .into(),
                format!(
                    "HTTP/1.1 405 Method Not Allowed\nContent-Type: text/html;charset=utf-8\n{common}\n\
                     Allow: GET\nContent-Length: 43\nConnection: close\n\n\
                     Method Not Allowed\n\nAvailable methods:\nGET\n"
                ),
            ),
            (
                "HEAD /index.css HTTP/1.1\nHost: a\nConnection: close\n\n".into(),
                format!("HTTP/1.1 200 OK\n{css} {css_length}\nConnection: close\n\n"),
            ),
            (
                format!(
                    "GET /index.css HTTP/1.1\nHost: a\nIf-None-Match: W/\"{etag}\"\nConnection: close\n\n"
                ),
                format!("HTTP/1.1 304 Not Modified\n{css} 0\nConnection: close\n\n"),
            ),
            (
                "HEAD /random HTTP/1.0\nConnection: keep-alive\n\nGET /index.html HTTP/1.0\n\n"
                    .into(),
                format!(
                    "HTTP/1.1 200 OK\nContent-Type: application/json\n{common}\nContent-Length: 0\n\
                     Connection: keep-alive\n\nHTTP/1.1 302 Found\nContent-Type: application/json\n{common}\n\
                     Location: /\nETag: 361038844\nContent-Length: 10\nConnection: close\n\n\
                     Redirected"
                ),
            ),
        ] {
            let response = send(&raw).replace('\r', "");
            let undated: Vec<&str> = response
                .split_inclusive('\n')
                .filter(|line| !line.starts_with("Date: "))
                .collect();
            assert_eq!(undated.concat(), expected);
        }

        // The body must not be mistaken for the next request.
        let keep_alive = send(
            "POST /random HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n\r\nabc\
             GET /random?count=0 HTTP/1.1\r\nHost: a\r\nIf-None-Match: 18153657\r\nConnection: close\r\n\r\n",
        );
        assert!(keep_alive.starts_with("HTTP/1.1 405 "));
        assert!(keep_alive.contains("}HTTP/1.1 304 Not Modified\r\n"));
    }
}
