use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::{Auth, Outcome, Redirect, Request};

#[derive(Clone, Debug)]
struct Captured {
    line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request<R: BufRead>(reader: &mut R) -> Option<Captured> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let line = line.trim_end_matches(['\r', '\n']).to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        let read = reader.read_line(&mut header).ok()?;
        if read == 0 {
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
    Some(Captured {
        line,
        headers,
        body,
    })
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    close: bool,
) {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn find_outcome_header<'a>(outcome: &'a Outcome, name: &str) -> Option<&'a str> {
    find_header(&outcome.headers, name)
}

fn make_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    redirect: Redirect,
    auth: Option<Auth>,
) -> Request {
    Request {
        method: method.to_owned(),
        url: url.to_owned(),
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body: body.to_vec(),
        timeout: Duration::from_secs(5),
        redirect,
        auth,
    }
}

fn ntlm_challenge(server_challenge: [u8; 8]) -> Vec<u8> {
    let mut message = Vec::new();
    message.extend_from_slice(b"NTLMSSP\0");
    message.extend_from_slice(&2u32.to_le_bytes());
    message.extend_from_slice(&[0u8; 8]); // TargetNameFields（空）
    message.extend_from_slice(&0x0088_8205u32.to_le_bytes());
    message.extend_from_slice(&server_challenge);
    message.extend_from_slice(&[0u8; 8]); // Reserved
    message.extend_from_slice(&4u16.to_le_bytes()); // TargetInfo Len
    message.extend_from_slice(&4u16.to_le_bytes()); // TargetInfo MaxLen
    message.extend_from_slice(&48u32.to_le_bytes()); // TargetInfo Offset
    message.extend_from_slice(&[0, 0, 0, 0]); // MsvAvEOL
    message
}

fn ntlm_field(message: &[u8], offset: usize) -> String {
    let len = u16::from_le_bytes([message[offset], message[offset + 1]]) as usize;
    let at = u32::from_le_bytes([
        message[offset + 4],
        message[offset + 5],
        message[offset + 6],
        message[offset + 7],
    ]) as usize;
    let bytes = &message[at..at + len];
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect::<Vec<_>>();
    String::from_utf16_lossy(&units)
}

fn one_shot_server(
    response_headers: Vec<(&'static str, &'static str)>,
    response_body: Vec<u8>,
) -> (String, Arc<Mutex<Option<Captured>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let request = read_request(&mut reader).expect("应收到完整 HTTP 请求");
        *recorder.lock().unwrap() = Some(request);
        write_response(
            reader.get_mut(),
            "200 OK",
            &response_headers,
            &response_body,
            true,
        );
    });
    (format!("http://{address}"), seen, handle)
}

#[test]
fn request_carries_custom_method_headers_and_binary_round_trip() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(None));
    let recorder = seen.clone();
    let response_body = vec![0, 255, 1, 128, b'\n', b'\r', 0, b'A'];
    let expected_response = response_body.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let request = read_request(&mut reader).expect("应收到完整 HTTP 请求");
        *recorder.lock().unwrap() = Some(request);
        write_response(
            reader.get_mut(),
            "207 Multi-Status",
            &[
                ("ETag", "\"abc\""),
                ("DAV", "1, 2"),
                ("X-Multi", "one"),
                ("X-Multi", "two"),
                ("Content-Type", "application/octet-stream"),
            ],
            &response_body,
            true,
        );
    });

    let url = format!("http://{address}/dav/%E4%B8%AD?x=1");
    let request_body = b"<dav>\0\xff</dav>".to_vec();
    let outcome = super::request(make_request(
        "PROPFIND",
        &url,
        &[("Depth", "1"), ("Content-Type", "application/xml")],
        &request_body,
        Redirect::Manual,
        None,
    ));
    handle.join().unwrap();

    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(outcome.status, Some(207));
    assert_eq!(outcome.body, expected_response);
    assert_eq!(find_outcome_header(&outcome, "etag"), Some("\"abc\""));
    assert_eq!(find_outcome_header(&outcome, "dav"), Some("1, 2"));
    assert_eq!(find_outcome_header(&outcome, "x-multi"), Some("one, two"));
    assert_eq!(
        find_outcome_header(&outcome, "content-type"),
        Some("application/octet-stream")
    );
    assert!(
        find_outcome_header(&outcome, "ETAG").is_some(),
        "响应头关键字应统一成小写"
    );

    let captured = seen.lock().unwrap().take().expect("服务端应记录到请求");
    assert!(
        captured.line.starts_with("PROPFIND /dav/"),
        "{}",
        captured.line
    );
    assert!(captured.line.contains("?x=1"), "{}", captured.line);
    assert_eq!(find_header(&captured.headers, "depth"), Some("1"));
    assert_eq!(
        find_header(&captured.headers, "content-type"),
        Some("application/xml")
    );
    assert_eq!(captured.body, request_body);
}

#[test]
fn request_reports_timeout_as_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream);
            let _ = read_request(&mut reader);
            thread::sleep(Duration::from_millis(400));
        }
    });
    let mut request = make_request(
        "GET",
        &format!("http://{address}/slow"),
        &[],
        b"",
        Redirect::Follow,
        None,
    );
    request.timeout = Duration::from_millis(80);
    let outcome = super::request(request);
    handle.join().unwrap();
    assert!(outcome.status.is_none());
    assert!(outcome.error.is_some());
    assert!(outcome.body.is_empty());
}

#[test]
fn basic_and_bearer_auth_set_authorization_headers() {
    let (base, seen, handle) = one_shot_server(vec![], b"basic-ok".to_vec());
    let outcome = super::request(make_request(
        "GET",
        &format!("{base}/basic"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Basic {
            username: "alice".to_owned(),
            password: "secret".to_owned(),
        }),
    ));
    handle.join().unwrap();
    assert_eq!(outcome.status, Some(200));
    assert_eq!(outcome.body, b"basic-ok");
    let captured = seen.lock().unwrap().take().unwrap();
    assert_eq!(
        find_header(&captured.headers, "authorization"),
        Some("Basic YWxpY2U6c2VjcmV0")
    );

    let (base, seen, handle) = one_shot_server(vec![], b"bearer-ok".to_vec());
    let outcome = super::request(make_request(
        "GET",
        &format!("{base}/bearer"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Bearer {
            token: "tok123".to_owned(),
        }),
    ));
    handle.join().unwrap();
    assert_eq!(outcome.status, Some(200));
    assert_eq!(outcome.body, b"bearer-ok");
    let captured = seen.lock().unwrap().take().unwrap();
    assert_eq!(
        find_header(&captured.headers, "authorization"),
        Some("Bearer tok123")
    );
}

#[test]
fn manual_redirect_stops_at_three_xx_and_follow_strips_auth_across_origin() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let _ = read_request(&mut reader).unwrap();
        write_response(
            reader.get_mut(),
            "302 Found",
            &[("Location", "http://127.0.0.1:1/never")],
            b"redirect body",
            true,
        );
    });
    let outcome = super::request(make_request(
        "GET",
        &format!("http://{address}/old"),
        &[],
        b"",
        Redirect::Manual,
        None,
    ));
    handle.join().unwrap();
    assert_eq!(outcome.status, Some(302));
    assert_eq!(
        find_outcome_header(&outcome, "location"),
        Some("http://127.0.0.1:1/never")
    );
    assert_eq!(outcome.body, b"redirect body");

    let (target_base, seen, target_handle) = one_shot_server(vec![], b"target-ok".to_vec());
    let target_url = format!("{target_base}/new");
    let target_for_redirect = target_url.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let redirect_handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let _ = read_request(&mut reader).unwrap();
        write_response(
            reader.get_mut(),
            "302 Found",
            &[("Location", &target_for_redirect)],
            b"",
            true,
        );
    });
    let outcome = super::request(make_request(
        "GET",
        &format!("http://{address}/old"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Basic {
            username: "alice".to_owned(),
            password: "secret".to_owned(),
        }),
    ));
    redirect_handle.join().unwrap();
    target_handle.join().unwrap();
    assert_eq!(outcome.status, Some(200));
    assert_eq!(outcome.body, b"target-ok");
    let target_request = seen.lock().unwrap().take().unwrap();
    assert!(
        find_header(&target_request.headers, "authorization").is_none(),
        "跨源重定向不能带 Authorization：{:?}",
        target_request.headers
    );
}

#[test]
fn digest_auth_handles_challenge_and_replays_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        for attempt in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let request = read_request(&mut reader).expect("应收到完整 HTTP 请求");
            recorder.lock().unwrap().push(request);
            if attempt == 0 {
                write_response(
                    reader.get_mut(),
                    "401 Unauthorized",
                    &[(
                        "WWW-Authenticate",
                        "Basic realm=\"fallback\", Digest realm=\"dav\", nonce=\"abc123\", qop=\"auth\", algorithm=MD5",
                    )],
                    b"",
                    true,
                );
            } else {
                write_response(reader.get_mut(), "200 OK", &[], b"digest-ok", true);
            }
        }
    });
    let body = vec![0, 255, 42, 7];
    let outcome = super::request(make_request(
        "PUT",
        &format!("http://{address}/dav/file.txt"),
        &[("Content-Type", "application/octet-stream")],
        &body,
        Redirect::Follow,
        Some(Auth::Digest {
            username: "alice".to_owned(),
            password: "secret".to_owned(),
        }),
    ));
    handle.join().unwrap();

    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(outcome.status, Some(200));
    assert_eq!(outcome.body, b"digest-ok");
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(find_header(&requests[0].headers, "authorization").is_none());
    assert_eq!(requests[0].body, body);
    let authorization =
        find_header(&requests[1].headers, "authorization").expect("第二次应带 Digest");
    assert!(authorization.starts_with("Digest "), "{authorization}");
    assert!(
        authorization.contains("username=\"alice\""),
        "{authorization}"
    );
    assert!(
        authorization.contains("uri=\"/dav/file.txt\""),
        "{authorization}"
    );
    assert_eq!(requests[1].body, body, "Digest 重发要重放原始请求体");
}

#[test]
fn digest_auth_retries_only_once_on_repeated_challenge() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let request = read_request(&mut reader).expect("应收到完整 HTTP 请求");
            recorder.lock().unwrap().push(request);
            write_response(
                reader.get_mut(),
                "401 Unauthorized",
                &[(
                    "WWW-Authenticate",
                    "Digest realm=\"dav\", nonce=\"abc123\", qop=\"auth\", algorithm=MD5",
                )],
                b"",
                true,
            );
        }
    });
    let outcome = super::request(make_request(
        "GET",
        &format!("http://{address}/dav/file.txt"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Digest {
            username: "alice".to_owned(),
            password: "wrong".to_owned(),
        }),
    ));
    handle.join().unwrap();
    assert_eq!(outcome.status, Some(401));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2, "错误密码不能无限重试");
    assert!(find_header(&requests[1].headers, "authorization").is_some());
}

#[test]
fn digest_auth_does_not_send_credentials_after_cross_origin_redirect() {
    let target_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target_address = target_listener.local_addr().unwrap();
    let target_seen = Arc::new(Mutex::new(Vec::new()));
    let target_recorder = target_seen.clone();
    let target_handle = thread::spawn(move || {
        let (stream, _) = target_listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let request = read_request(&mut reader).expect("目标应收到请求");
        target_recorder.lock().unwrap().push(request);
        write_response(
            reader.get_mut(),
            "401 Unauthorized",
            &[(
                "WWW-Authenticate",
                "Digest realm=\"target\", nonce=\"abc123\", qop=\"auth\", algorithm=MD5",
            )],
            b"",
            true,
        );
    });
    let target_url = format!("http://{target_address}/target");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let redirect_url = target_url.clone();
    let redirect_handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let _ = read_request(&mut reader).unwrap();
        write_response(
            reader.get_mut(),
            "302 Found",
            &[("Location", &redirect_url)],
            b"",
            true,
        );
    });
    let outcome = super::request(make_request(
        "GET",
        &format!("http://{address}/old"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Digest {
            username: "alice".to_owned(),
            password: "secret".to_owned(),
        }),
    ));
    redirect_handle.join().unwrap();
    target_handle.join().unwrap();
    assert_eq!(outcome.status, Some(401));
    let requests = target_seen.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        find_header(&requests[0].headers, "authorization").is_none(),
        "跨源后不能用 Digest 回发凭据"
    );
}

#[test]
fn ntlm_handshake_reuses_connection_and_replays_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let challenge_bytes = [1u8, 2, 3, 4, 5, 6, 7, 8];
    let type2 = ntlm_challenge(challenge_bytes);
    let challenge_header = format!("NTLM {}", STANDARD.encode(&type2));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        for attempt in 0..2 {
            let request = read_request(&mut reader).expect("NTLM 第二步应复用同一连接");
            recorder.lock().unwrap().push(request);
            if attempt == 0 {
                write_response(
                    reader.get_mut(),
                    "401 Unauthorized",
                    &[
                        ("WWW-Authenticate", "Negotiate"),
                        ("WWW-Authenticate", &challenge_header),
                    ],
                    b"",
                    false,
                );
            } else {
                write_response(reader.get_mut(), "200 OK", &[], b"ntlm-ok", false);
            }
        }
    });
    let body = vec![0, 1, 255, 65];
    let outcome = super::request(make_request(
        "PUT",
        &format!("http://{address}/dav/file.txt"),
        &[],
        &body,
        Redirect::Follow,
        Some(Auth::Ntlm {
            username: "alice".to_owned(),
            password: "secret".to_owned(),
            domain: "CORP".to_owned(),
            workstation: "WS".to_owned(),
        }),
    ));
    handle.join().unwrap();
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(outcome.status, Some(200));
    assert_eq!(outcome.body, b"ntlm-ok");

    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let first_token = find_header(&requests[0].headers, "authorization")
        .expect("第一步应有 Type1")
        .strip_prefix("NTLM ")
        .unwrap();
    let first_bytes = STANDARD.decode(first_token).unwrap();
    assert_eq!(&first_bytes[0..8], b"NTLMSSP\0");
    assert_eq!(
        u32::from_le_bytes(first_bytes[8..12].try_into().unwrap()),
        1
    );
    assert_eq!(requests[0].body, body);

    let second_token = find_header(&requests[1].headers, "authorization")
        .expect("第二步应有 Type3")
        .strip_prefix("NTLM ")
        .unwrap();
    let second_bytes = STANDARD.decode(second_token).unwrap();
    assert_eq!(&second_bytes[0..8], b"NTLMSSP\0");
    assert_eq!(
        u32::from_le_bytes(second_bytes[8..12].try_into().unwrap()),
        3
    );
    assert_eq!(ntlm_field(&second_bytes, 28), "CORP");
    assert_eq!(ntlm_field(&second_bytes, 36), "alice");
    assert_eq!(ntlm_field(&second_bytes, 44), "WS");
    let nt_len = u16::from_le_bytes([second_bytes[20], second_bytes[21]]) as usize;
    assert!(nt_len > 16, "Type3 应带 NTLMv2 响应");
    assert_eq!(requests[1].body, body, "NTLM 重发要重放原始请求体");
}

#[test]
fn ntlm_auth_does_not_loop_after_rejected_credentials() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let challenge = [9u8, 8, 7, 6, 5, 4, 3, 2];
    let type2 = ntlm_challenge(challenge);
    let challenge_header = format!("NTLM {}", STANDARD.encode(&type2));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        for _ in 0..2 {
            let request = read_request(&mut reader).expect("应收到两次 NTLM 请求");
            recorder.lock().unwrap().push(request);
            write_response(
                reader.get_mut(),
                "401 Unauthorized",
                &[("WWW-Authenticate", &challenge_header)],
                b"",
                false,
            );
        }
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        if let Some(third) = read_request(&mut reader) {
            recorder.lock().unwrap().push(third);
        }
    });
    let outcome = super::request(make_request(
        "GET",
        &format!("http://{address}/dav/file.txt"),
        &[],
        b"",
        Redirect::Follow,
        Some(Auth::Ntlm {
            username: "alice".to_owned(),
            password: "wrong".to_owned(),
            domain: "CORP".to_owned(),
            workstation: "WS".to_owned(),
        }),
    ));
    handle.join().unwrap();
    assert_eq!(outcome.status, Some(401));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2, "认证失败后不能继续重试");
}
