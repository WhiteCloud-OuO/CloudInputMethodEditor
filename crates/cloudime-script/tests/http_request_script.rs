use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cloudime_script::Runtime;
use cloudime_script::mlua::LuaString;

const MANIFEST: &str = "cloudime.script{ api = 2, trigger_condition = 'combination_key', \
    combination_modifiers = 'none', keys = { 'a' }, budget = 1000000, timeout = 10000, \
    sync = false, handover = 'callback', on_error = false }\n";

fn script_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cloudime-script-http-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_script(dir: &Path, source: &str) {
    let folder = dir.join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("demo.lua"), format!("{MANIFEST}{source}")).unwrap();
}

fn wait_for_responses(runtime: &Runtime) -> Vec<cloudime_script::mlua::Table> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut responses = Vec::new();
    loop {
        let candidates = runtime.lua().create_table().unwrap();
        responses.extend(runtime.poll_requests(candidates));
        if !runtime.has_pending_requests() {
            return responses;
        }
        if Instant::now() > deadline {
            panic!("等不到 HTTP 回调");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

struct Captured {
    line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request<R: BufRead>(reader: &mut R) -> Captured {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let line = line.trim_end_matches(['\r', '\n']).to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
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
        reader.read_exact(&mut body).unwrap();
    }
    Captured {
        line,
        headers,
        body,
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn http_request_sends_binary_and_exposes_response_headers_and_bytes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let request = read_request(&mut reader);
        *recorder.lock().unwrap() = Some(request);
        let body = [0u8, 255, 128, b'A', b'\n'];
        let head = format!(
            "HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\nETag: \"etag-1\"\r\nX-Multi: one\r\nX-Multi: two\r\nConnection: close\r\n\r\n",
            body.len()
        );
        reader.get_mut().write_all(head.as_bytes()).unwrap();
        reader.get_mut().write_all(&body).unwrap();
    });
    let url = format!("http://{address}/dav/file.bin");
    let dir = script_dir("binary");
    write_script(
        &dir,
        &format!(
            "cloudime.on('startup', function()\n\
                 cloudime.http_request([[{url}]], {{\n\
                     method = 'PUT',\n\
                     timeout_ms = 5000,\n\
                     headers = {{ ['Content-Type'] = 'application/octet-stream', ['If-None-Match'] = '*' }},\n\
                     body = string.char(0, 255, 1, 65),\n\
                 }}, function(result)\n\
                     got_status = result.status\n\
                     got_etag = result.headers.etag\n\
                     got_multi = result.headers['x-multi']\n\
                     got_body = result.body\n\
                     return {{ notice = 'done' }}\n\
                 end)\n\
             end)\n"
        ),
    );
    let runtime = Runtime::load(&dir, &[]);
    let payload = runtime.lua().create_table().unwrap();
    runtime.dispatch("startup", payload, None);
    assert!(runtime.has_pending_requests());
    let responses = wait_for_responses(&runtime);
    handle.join().unwrap();

    assert_eq!(responses.len(), 1);
    let notice: String = responses[0].get("notice").unwrap();
    assert_eq!(notice, "done");
    assert_eq!(
        runtime.lua().globals().get::<u16>("got_status").unwrap(),
        207
    );
    assert_eq!(
        runtime.lua().globals().get::<String>("got_etag").unwrap(),
        "\"etag-1\""
    );
    assert_eq!(
        runtime.lua().globals().get::<String>("got_multi").unwrap(),
        "one, two"
    );
    let body: LuaString = runtime.lua().globals().get("got_body").unwrap();
    assert_eq!(&*body.as_bytes(), &[0u8, 255, 128, b'A', b'\n']);
    assert!(!runtime.has_pending_requests());

    let request = seen.lock().unwrap().take().unwrap();
    assert!(
        request.line.starts_with("PUT /dav/file.bin "),
        "{}",
        request.line
    );
    assert_eq!(header(&request.headers, "if-none-match"), Some("*"));
    assert_eq!(
        header(&request.headers, "content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(request.body, [0u8, 255, 1, 65]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn http_request_validates_options_before_spawning_a_request() {
    let runtime = Runtime::none();
    let cases = [
        (
            "cloudime.http_request('http://127.0.0.1:1/', { timeout_ms = 1000 }, function() end)",
            "method",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET' }, function() end)",
            "timeout_ms",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET', timeout_ms = 0 }, function() end)",
            "响应时间限制",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = '坏 方法', timeout_ms = 1000 }, function() end)",
            "方法不合法",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET', timeout_ms = 1000, headers = { ['坏 名字'] = 'x' } }, function() end)",
            "表头名字不合法",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET', timeout_ms = 1000, auth = { scheme = 'magic' } }, function() end)",
            "auth.scheme",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET', timeout_ms = 1000, auth = { scheme = 'bearer' } }, function() end)",
            "token",
        ),
        (
            "cloudime.http_request('http://127.0.0.1:1/', { method = 'GET', timeout_ms = 1000, auth = { scheme = 'basic', username = 'u', password = 'p' }, headers = { Authorization = 'x' } }, function() end)",
            "Authorization",
        ),
    ];
    for (source, expected) in cases {
        let error = runtime.lua().load(source).exec().unwrap_err().to_string();
        assert!(
            error.contains(expected),
            "{source} 应报含「{expected}」的错，实际：{error}"
        );
        assert!(!runtime.has_pending_requests(), "{source} 不应发出请求");
    }
}

#[test]
fn http_request_maps_lua_auth_and_bearer_to_header() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let request = read_request(&mut reader);
        *recorder.lock().unwrap() = Some(request);
        let body = b"ok";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        reader.get_mut().write_all(head.as_bytes()).unwrap();
        reader.get_mut().write_all(body).unwrap();
    });
    let url = format!("http://{address}/auth");
    let dir = script_dir("auth");
    write_script(
        &dir,
        &format!(
            "cloudime.on('startup', function()\n\
                 cloudime.http_request([[{url}]], {{\n\
                     method = 'GET',\n\
                     timeout_ms = 5000,\n\
                     redirect = 'manual',\n\
                     auth = {{ scheme = 'bearer', token = 'tok123' }},\n\
                 }}, function(result)\n\
                     got_auth_status = result.status\n\
                     return {{ notice = 'done' }}\n\
                 end)\n\
             end)\n"
        ),
    );
    let runtime = Runtime::load(&dir, &[]);
    let payload = runtime.lua().create_table().unwrap();
    runtime.dispatch("startup", payload, None);
    let responses = wait_for_responses(&runtime);
    handle.join().unwrap();
    assert_eq!(responses.len(), 1);
    assert_eq!(
        runtime
            .lua()
            .globals()
            .get::<u16>("got_auth_status")
            .unwrap(),
        200
    );
    let request = seen.lock().unwrap().take().unwrap();
    assert_eq!(
        header(&request.headers, "authorization"),
        Some("Bearer tok123")
    );
    let _ = std::fs::remove_dir_all(dir);
}
