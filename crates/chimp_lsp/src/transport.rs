//! LSP base protocol framing: `Content-Length` header, blank line, JSON body.

use std::io::{BufRead, Write};

use serde_json::Value;

use crate::{Error, Result};

/// Writes one framed message and flushes.
///
/// # Errors
/// Pipe failures.
pub fn write_message(out: &mut impl Write, message: &Value) -> Result<()> {
    let body = serde_json::to_vec(message)?;
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()?;
    Ok(())
}

/// Reads one framed message; `Ok(None)` at a clean end of stream.
///
/// # Errors
/// Missing `Content-Length`, truncated body, or invalid JSON.
pub fn read_message(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return if saw_header {
                Err(Error::Protocol("stream ended inside a header".into()))
            } else {
                Ok(None)
            };
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        saw_header = true;
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.ok_or_else(|| Error::Protocol("missing Content-Length".into()))?;
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}
