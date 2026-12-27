use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::*;

struct Request {
    line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let line = line.trim_end_matches(['\r', '\n']).to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let header = header.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request {
        line,
        headers,
        body,
    })
}

fn write_response(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn lists_gets_puts_and_creates_directories() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&seen);
    let propfind = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
  <D:response><D:href>/dav/configs/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
  <D:response><D:href>/dav/configs/a%20b.zip</D:href><D:propstat><D:prop><D:getetag>"abc"</D:getetag><D:getcontentlength>3</D:getcontentlength><D:getlastmodified>Sun, 27 Dec 2026 04:00:00 GMT</D:getlastmodified><D:resourcetype/></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
</D:multistatus>"#;
    let handle = thread::spawn(move || {
        for index in 0..5 {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let request = read_request(&mut reader).unwrap();
            let status = match index {
                0 => "207 Multi-Status",
                1 => "200 OK",
                2 | 3 => "201 Created",
                _ => "201 Created",
            };
            let headers: &[(&str, &str)] = match index {
                0 => &[("Content-Type", "application/xml")],
                1 => &[("Content-Type", "application/http"), ("ETag", "\"xyz\"")],
                4 => &[("ETag", "\"new\"")],
                _ => &[],
            };
            let body: &[u8] = match index {
                0 => propfind.as_bytes(),
                _ => b"",
            };
            write_response(
                &mut reader.get_mut().try_clone().unwrap(),
                status,
                headers,
                body,
            );
            recorder.lock().unwrap().push(request);
        }
    });
    let client = Client::new(Config {
        base_url: format!("http://{address}/dav/"),
        port: None,
        timeout_ms: 5000,
        headers: BTreeMap::from([("X-Test".to_owned(), "yes".to_owned())]),
        auth: Some(Auth::Basic {
            username: "user".to_owned(),
            password: "pass".to_owned(),
        }),
    })
    .unwrap();

    let entries = client.list("configs").unwrap();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].is_collection);
    assert_eq!(entries[0].name, "a b.zip");
    assert_eq!(entries[0].path, "configs/a b.zip");
    assert_eq!(entries[0].etag.as_deref(), Some("\"abc\""));
    assert_eq!(entries[0].content_length, Some(3));

    let download = client.get("configs/a b.zip").unwrap();
    assert_eq!(download.body, b"");
    assert_eq!(download.etag.as_deref(), Some("\"xyz\""));
    client.mkdir_p("configs/sub").unwrap();
    let put = client
        .put("configs/new.zip", b"zip!", PutCondition::IfNoneMatch)
        .unwrap();
    assert_eq!(put.etag.as_deref(), Some("\"new\""));
    handle.join().unwrap();

    let seen = seen.lock().unwrap();
    assert!(seen[0].line.starts_with("PROPFIND /dav/configs "));
    assert_eq!(header(&seen[0].headers, "depth"), Some("1"));
    assert_eq!(header(&seen[0].headers, "x-test"), Some("yes"));
    assert_eq!(
        header(&seen[0].headers, "authorization").map(str::to_owned),
        Some(format!("Basic {}", STANDARD.encode("user:pass")))
    );
    assert!(seen[1].line.starts_with("GET /dav/configs/a%20b.zip "));
    assert!(seen[2].line.starts_with("MKCOL /dav/configs "));
    assert_eq!(header(&seen[2].headers, "depth"), None);
    assert!(seen[3].line.starts_with("MKCOL /dav/configs/sub "));
    assert!(seen[4].line.starts_with("PUT /dav/configs/new.zip "));
    assert_eq!(header(&seen[4].headers, "if-none-match"), Some("*"));
    assert_eq!(
        header(&seen[4].headers, "content-type"),
        Some("application/zip")
    );
    assert_eq!(seen[4].body, b"zip!");
}
