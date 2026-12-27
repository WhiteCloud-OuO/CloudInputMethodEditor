//! 从 `WWW-Authenticate` 响应头里拆出各个认证挑战。

use reqwest::header::{HeaderMap, WWW_AUTHENTICATE};

/// 把响应里的 `WWW-Authenticate` 拆成一个个 `Scheme params...` 挑战串。
pub(super) fn challenges(headers: &HeaderMap) -> Vec<String> {
    let mut out = Vec::new();
    for value in headers.get_all(WWW_AUTHENTICATE).iter() {
        let Ok(text) = value.to_str() else {
            continue;
        };
        out.extend(split_challenges(text));
    }
    out
}

/// 找指定 scheme 的所有挑战（保留原始挑战串，含 scheme）。
pub(super) fn with_scheme(headers: &HeaderMap, scheme: &str) -> Vec<String> {
    challenges(headers)
        .into_iter()
        .filter(|chunk| scheme_of(chunk).0.eq_ignore_ascii_case(scheme))
        .collect()
}

/// 找带 token 的 NTLM 挑战（完整挑战串，含 scheme）；只有裸 `NTLM` 时返回 `None`。
pub(super) fn ntlm_challenge(headers: &HeaderMap) -> Option<String> {
    with_scheme(headers, "ntlm")
        .into_iter()
        .find(|chunk| !scheme_of(chunk).1.is_empty())
}

fn scheme_of(chunk: &str) -> (&str, &str) {
    let trimmed = chunk.trim_start();
    let end = trimmed
        .find(|character: char| character.is_ascii_whitespace())
        .unwrap_or(trimmed.len());
    (&trimmed[..end], trimmed[end..].trim_start())
}

/// 多个挑战可以挤在一个头里（`Basic realm="x", Digest realm="y", ...`），
/// 也可能各自一个头；参数里的逗号（如 `qop="auth, auth-int"`）不能当分隔。
fn split_challenges(value: &str) -> Vec<String> {
    let bytes = value.as_bytes();
    let len = bytes.len();
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut index = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    while index < len {
        let byte = bytes[index];
        if in_quotes {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_quotes = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_quotes = true;
            index += 1;
            continue;
        }
        if byte == b',' {
            let mut token_start = index + 1;
            while token_start < len && (bytes[token_start] == b' ' || bytes[token_start] == b'\t') {
                token_start += 1;
            }
            let mut token_end = token_start;
            while token_end < len && is_token_byte(bytes[token_end]) {
                token_end += 1;
            }
            let mut after = token_end;
            while after < len && (bytes[after] == b' ' || bytes[after] == b'\t') {
                after += 1;
            }
            // 逗号后是「token 空白」就是下一个 scheme；是「token=」就还是参数。
            if token_end > token_start && (after >= len || bytes[after] != b'=') {
                let chunk = value[start..index].trim();
                if !chunk.is_empty() {
                    chunks.push(chunk.to_owned());
                }
                start = token_start;
                index = token_start;
                continue;
            }
        }
        index += 1;
    }
    let last = value[start..].trim();
    if !last.is_empty() {
        chunks.push(last.to_owned());
    }
    chunks
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}
