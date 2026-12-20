//! Minimal HTTP/1.1 client for Ollama's local API (plain HTTP, loopback by default). Handles chunked and
//! length-delimited bodies; Ollama streams newline-delimited JSON.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};

pub fn origin(url: &str) -> Result<SocketAddr> {
    let host = url.strip_prefix("http://").context("Expected a numeric loopback HTTP origin")?;
    let addr =
        host.parse::<SocketAddr>().context("Use http://127.0.0.1:11434 or a numeric loopback origin with port")?;
    ensure!(addr.ip().is_loopback() && addr.port() > 0 && !host.contains('%'), "Local mode requires loopback");
    Ok(addr)
}
fn connect(url: &str) -> Result<(TcpStream, String)> {
    let host = url.strip_prefix("http://").context("only HTTP origins supported")?;
    ensure!(
        !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || b".[]:-".contains(&c)),
        "Invalid HTTP origin"
    );
    let address =
        if let Ok(a) = origin(url) { a } else { host.to_socket_addrs()?.next().context("cannot resolve endpoint")? };
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
    ensure!(stream.peer_addr()? == address, "Unexpected peer");
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_read_timeout(Some(Duration::from_secs(600)))?;
    Ok((stream, host.to_owned()))
}

fn request(url: &str, method: &str, path: &str, body: Option<&Value>) -> Result<BufReader<TcpStream>> {
    let body = body.map(serde_json::to_vec).transpose()?.unwrap_or_default();
    request_bytes(url, method, path, &body)
}

/// A request with a body given as JSON text (kept exactly as written, key order included).
fn request_bytes(url: &str, method: &str, path: &str, body: &[u8]) -> Result<BufReader<TcpStream>> {
    let (mut stream, host) = connect(url)?;
    let mut head =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n");
    if !body.is_empty() {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    Ok(BufReader::new(stream))
}

/// Reads the status line and headers; returns whether the body is chunked and its length if given.
fn response_head(reader: &mut impl BufRead) -> Result<(bool, Option<usize>)> {
    let mut line = String::new();
    ensure!(
        reader.take(16385).read_line(&mut line)? > 0 && line.ends_with('\n'),
        "Incomplete or oversized HTTP header"
    );
    let status: u16 = line.split_whitespace().nth(1).and_then(|code| code.parse().ok()).context("bad HTTP response")?;
    let (mut chunked, mut length) = (false, None);
    loop {
        line.clear();
        ensure!(
            reader.take(16385).read_line(&mut line)? > 0 && line.ends_with('\n'),
            "Incomplete or oversized HTTP header"
        );
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
                "content-length" => {
                    ensure!(length.is_none(), "Duplicate HTTP length");
                    length = Some(value.parse()?);
                }
                _ => {}
            }
        }
    }
    ensure!(status == 200, "Ollama answered HTTP {status}");
    ensure!(!chunked || length.is_none(), "Ambiguous HTTP framing");
    Ok((chunked, length))
}

/// Calls `line` with every complete line of the body.
fn body_lines(
    reader: &mut impl BufRead,
    chunked: bool,
    length: Option<usize>,
    line: &mut dyn FnMut(&str) -> Result<bool>,
) -> Result<()> {
    fn feed(bytes: &[u8], pending: &mut Vec<u8>, line: &mut dyn FnMut(&str) -> Result<bool>) -> Result<bool> {
        pending.extend_from_slice(bytes);
        while let Some(end) = pending.iter().position(|&byte| byte == b'\n') {
            let text: Vec<u8> = pending.drain(..=end).collect();
            if !line(std::str::from_utf8(&text)?.trim())? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    let mut pending = Vec::new();
    let mut remaining = 8 * 1024 * 1024usize;
    if chunked {
        loop {
            let mut size = String::new();
            ensure!(reader.take(1025).read_line(&mut size)? > 0 && size.ends_with("\r\n"), "Invalid HTTP chunk size");
            let size =
                usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).context("bad chunk size")?;
            if size == 0 {
                break;
            }
            remaining = remaining.checked_sub(size).context("Response too large")?;
            let mut chunk = vec![0; size];
            reader.read_exact(&mut chunk)?;
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf)?;
            ensure!(crlf == *b"\r\n", "Invalid chunk");
            if !feed(&chunk, &mut pending, line)? {
                return Ok(());
            }
        }
    } else {
        let mut all = Vec::new();
        ensure!(length.unwrap_or(0) <= remaining, "Response too large");
        reader.take(length.unwrap_or(remaining + 1) as u64).read_to_end(&mut all)?;
        ensure!(
            all.len() <= remaining && length.is_none_or(|n| n == all.len()),
            "Incomplete or oversized HTTP response"
        );
        if !feed(&all, &mut pending, line)? {
            return Ok(());
        }
    }
    if !pending.is_empty() {
        line(std::str::from_utf8(&pending)?.trim())?;
    }
    Ok(())
}

pub fn metadata(url: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut reader = request(url, if body.is_some() { "POST" } else { "GET" }, path, body)?;
    reader.get_ref().set_read_timeout(Some(Duration::from_secs(6)))?;
    let (chunked, length) = response_head(&mut reader)?;
    let mut text = String::new();
    body_lines(&mut reader, chunked, length, &mut |s| {
        text.push_str(s);
        Ok(true)
    })?;
    let value: Value = serde_json::from_str(&text)?;
    ensure!(value.is_object() && value.get("error").is_none(), "Invalid metadata at {path}");
    Ok(value)
}
pub fn ollama_models(url: &str) -> Result<Vec<String>> {
    let value = metadata(url, "/api/tags", None)?;
    let mut models: Vec<String> = value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["name"].as_str().map(String::from))
        .collect();
    models.sort();
    Ok(models)
}

/// A clean HTTP close can still leave an incomplete generation.
fn validate_end(event: &Value) -> Result<()> {
    ensure!(event["done"] == true, "Ollama reply ended before done=true");
    match event.get("done_reason") {
        None => Ok(()),
        Some(reason) if reason.as_str() == Some("stop") => Ok(()),
        Some(reason) if reason.as_str() == Some("length") => bail!("Ollama hit its output or context limit"),
        _ => bail!("Ollama returned an unexpected completion reason"),
    }
}

fn counters(event: &Value) -> Value {
    let mut result = json!({});
    for name in ["load_duration", "total_duration", "eval_duration", "prompt_eval_count", "eval_count"] {
        result[name] = json!(event[name].as_u64());
    }
    result
}

pub fn ollama_chat(
    url: &str,
    model: &str,
    prompt: &str,
    thinking: bool,
    on_text: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<(String, Value)> {
    let mut body = json!({"model": model, "stream": true,"truncate":false,"shift":false,"options":{"num_ctx":4096,"num_predict":768}, "messages": [{"role": "user", "content": prompt}]});
    if thinking {
        body["think"] = json!(false);
    }
    let mut reader = request(url, "POST", "/api/chat", Some(&body))?;
    let (chunked, length) = response_head(&mut reader)?;
    let mut answer = String::new();
    let mut finished = false;
    let mut usage = Value::Null;
    body_lines(&mut reader, chunked, length, &mut |line| {
        if line.is_empty() {
            return Ok(true);
        }
        let event: Value = serde_json::from_str(line).context("unexpected Ollama stream line")?;
        ensure!(event.get("error").is_none(), "Ollama stream interrupted");
        ensure!(!finished && event["done"].is_boolean(), "Malformed or duplicate Ollama event");
        if model.ends_with(":local") {
            check_identity(&event, model)?;
        }
        if let Some(text) = event["message"]["content"].as_str() {
            answer.push_str(text);
            on_text(text)?;
        }
        if event["done"] == true {
            validate_end(&event)?;
            finished = true;
            usage = counters(&event);
        }
        Ok(true)
    })?;
    ensure!(finished, "Ollama stream ended before done=true");
    ensure!(!answer.trim().is_empty(), "Empty Ollama answer");
    Ok((answer, usage))
}

/// One reply that follows `schema` (JSON text; its key order is the order the model writes the keys in), no
/// streaming, for AssCode's own tool loop when no guard is in between.
fn check_identity(event: &Value, model: &str) -> Result<()> {
    ensure!(event["done"] != true || event["done_reason"] == "stop", "Missing or unexpected local stop reason");
    let id = event["model"].as_str().context("Missing response model")?;
    ensure!(
        (id == model || Some(id) == model.strip_suffix(":local")) && crate::local::on_device(event),
        "Ollama response identity mismatch"
    );
    Ok(())
}
pub fn ollama_generate(url: &str, model: &str, prompt: &str, schema: &str, thinking: bool) -> Result<(String, Value)> {
    let schema: &serde_json::value::RawValue = serde_json::from_str(schema).context("invalid reply schema")?;
    let body = format!(
        r#"{{"model":{},"prompt":{},"stream":false,"format":{},"truncate":false,"shift":false,"options":{{"temperature":0,"num_ctx":4096,"num_predict":768}},"keep_alive":"60s"{}}}"#,
        json!(model),
        json!(prompt),
        schema.get(),
        if thinking { r#","think":false"# } else { "" }
    );
    let mut reader = request_bytes(url, "POST", "/api/generate", body.as_bytes())?;
    let (chunked, length) = response_head(&mut reader)?;
    let mut text = String::new();
    body_lines(&mut reader, chunked, length, &mut |line| {
        text.push_str(line);
        Ok(true)
    })?;
    let event: Value = serde_json::from_str(&text).context("unexpected Ollama reply")?;
    ensure!(event.get("error").is_none(), "Ollama generation failed");
    validate_end(&event)?;
    if model.ends_with(":local") {
        check_identity(&event, model)?;
    }
    let text = event["response"].as_str().context("Ollama sent no response")?;
    ensure!(!text.trim().is_empty(), "Empty response");
    Ok((text.to_owned(), counters(&event)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_ndjson() {
        let body = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                    e\r\n{\"a\":1}\n{\"b\":2\r\n3\r\n}\n\n\r\n0\r\n\r\n";
        let mut reader = BufReader::new(body.as_bytes());
        let (chunked, length) = response_head(&mut reader).unwrap();
        assert!(chunked && length.is_none());
        let mut lines = Vec::new();
        body_lines(&mut reader, chunked, length, &mut |line| {
            if !line.is_empty() {
                lines.push(line.to_owned());
            }
            Ok(true)
        })
        .unwrap();
        assert_eq!(lines, ["{\"a\":1}", "{\"b\":2}"]);
    }

    /// The direct path other users get: a fake Ollama on an ephemeral loopback port (test only).
    #[test]
    fn streams_a_chat_from_a_fake_ollama() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut buffer = [0u8; 4096];
            let complete = |request: &str| {
                let Some((head, body)) = request.split_once("\r\n\r\n") else { return false };
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .and_then(|n| n.parse::<usize>().ok());
                length.is_some_and(|length| body.len() >= length)
            };
            while !complete(&request) {
                let read = std::io::Read::read(&mut socket, &mut buffer).unwrap();
                assert!(read > 0, "request ended early: {request}");
                request.push_str(&String::from_utf8_lossy(&buffer[..read]));
            }
            let lines = [
                "{\"message\":{\"content\":\"po\"},\"done\":false}\n",
                "{\"message\":{\"content\":\"ng\"},\"done\":true}\n",
            ];
            let mut body = String::new();
            for line in lines {
                body.push_str(&format!("{:x}\r\n{line}\r\n", line.len()));
            }
            body.push_str("0\r\n\r\n");
            socket
                .write_all(format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{body}").as_bytes())
                .unwrap();
            request
        });
        let mut pieces = Vec::new();
        let (answer, _) = ollama_chat(&url, "tiny", "ping", false, &mut |text| {
            pieces.push(text.to_owned());
            Ok(())
        })
        .unwrap();
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/chat HTTP/1.1"));
        assert!(request.contains("\"model\":\"tiny\""));
        assert_eq!(answer, "pong");
        assert_eq!(pieces, ["po", "ng"]);
    }

    #[test]
    fn rejects_missing_terminal_event_under_each_http_framing() {
        for mode in ["length", "chunked", "close"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&socket);
                let mut length = None;
                loop {
                    let mut header = String::new();
                    assert!(request.read_line(&mut header).unwrap() > 0);
                    if header == "\r\n" {
                        break;
                    }
                    if let Some(n) = header.strip_prefix("Content-Length: ") {
                        length = Some(n.trim().parse::<usize>().unwrap())
                    }
                }
                let mut data = vec![0; length.unwrap()];
                request.read_exact(&mut data).unwrap();
                let body = "{\"message\":{\"content\":\"part\"},\"done\":false}\n";
                let response = match mode {
                    "chunked" => format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n", body.len()),
                    "length" => format!("Content-Length: {}\r\n\r\n{body}", body.len()),
                    _ => format!("Connection: close\r\n\r\n{body}"),
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\n{response}").as_bytes()).unwrap();
            });
            let mut partial = String::new();
            let result = ollama_chat(&url, "tiny", "ping", false, &mut |text| {
                partial.push_str(text);
                Ok(())
            });
            server.join().unwrap();
            assert_eq!(partial, "part");
            assert!(result.unwrap_err().to_string().contains("before done=true"));
        }
    }

    #[test]
    fn rejects_cut_off_and_non_generation_results() {
        for event in [
            json!({}),
            json!({"done":false}),
            json!({"done":"true"}),
            json!({"done":true,"done_reason":"length"}),
            json!({"done":true,"done_reason":"load"}),
            json!({"done":true,"done_reason":"unload"}),
        ] {
            assert!(validate_end(&event).is_err());
        }
        assert!(validate_end(&json!({"done":true})).is_ok());
        assert!(validate_end(&json!({"done":true,"done_reason":"stop"})).is_ok());
    }

    #[test]
    fn http_error_is_reported() {
        let body = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nno model\n";
        let error = response_head(&mut BufReader::new(body.as_bytes())).unwrap_err();
        assert!(format!("{error}").contains("404"));
    }
}
