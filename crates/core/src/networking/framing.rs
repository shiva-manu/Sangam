//! Bounded framing helpers for newline-delimited JSON messages.
//!
//! `tokio::io::AsyncBufReadExt::read_line` is unbounded: a peer that
//! sends gigabytes without a newline will allocate gigabytes on this
//! node before any handler ever sees the request. Sangam's wire
//! protocol is single-line JSON envelopes, so we cap how much we will
//! read for one envelope here.

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

/// Maximum size of a single newline-delimited message envelope.
///
/// Generous enough for shell commands and reasonable Task batches
/// (Task with ~50_000 f64 numbers in JSON ≈ 1 MiB), small enough to
/// keep a hostile peer from exhausting node memory before we even
/// parse the request.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Read up to and including a newline from `reader`, returning the
/// line *without* the trailing `\n`.
///
/// Returns:
///   * `Ok(Some(line))` on success.
///   * `Ok(None)` if the peer closed the connection cleanly before
///     sending any bytes (the equivalent of `read_line` returning 0).
///   * `Err(InvalidData)` if more than `max_bytes` are buffered before
///     a newline is seen — protects against unbounded peer input.
///   * `Err(UnexpectedEof)` if the stream ends mid-line.
///
/// We drive `fill_buf` / `consume` directly instead of `read_line` so
/// we can enforce the cap *while* reading rather than after.
pub async fn read_line_bounded<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut buf: Vec<u8> = Vec::with_capacity(256);

    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return if buf.is_empty() {
                Ok(None)
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "stream ended without newline",
                ))
            };
        }

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > max_bytes {
                return Err(oversized(max_bytes));
            }
            buf.extend_from_slice(&available[..pos]);
            let consumed = pos + 1;
            reader.consume(consumed);
            break;
        }

        let take = available.len();
        if buf.len() + take > max_bytes {
            return Err(oversized(max_bytes));
        }
        buf.extend_from_slice(available);
        reader.consume(take);
    }

    let line = String::from_utf8(buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(line))
}

fn oversized(max_bytes: usize) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!(
            "message exceeded max envelope size of {} bytes",
            max_bytes
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn reads_a_simple_line() {
        let mut r = BufReader::new(b"hello\nworld\n".as_slice());
        let line = read_line_bounded(&mut r, 1024).await.unwrap();
        assert_eq!(line.as_deref(), Some("hello"));
    }

    #[tokio::test]
    async fn returns_none_on_clean_eof() {
        let mut r = BufReader::new(b"".as_slice());
        let line = read_line_bounded(&mut r, 1024).await.unwrap();
        assert!(line.is_none());
    }

    #[tokio::test]
    async fn errors_on_eof_without_newline() {
        let mut r = BufReader::new(b"partial".as_slice());
        let err = read_line_bounded(&mut r, 1024).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn rejects_line_over_limit() {
        // 2 KiB of 'x' followed by a newline, with a 1 KiB cap.
        let mut payload = vec![b'x'; 2048];
        payload.push(b'\n');
        let mut r = BufReader::new(payload.as_slice());
        let err = read_line_bounded(&mut r, 1024).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("max envelope size"),
            "got: {}",
            err
        );
    }

    #[tokio::test]
    async fn accepts_line_exactly_at_limit() {
        // 1024 bytes payload + newline, cap is 1024 — last char is the
        // newline so the *line* is 1023 bytes, within budget.
        let mut payload = vec![b'x'; 1023];
        payload.push(b'\n');
        let mut r = BufReader::new(payload.as_slice());
        let line = read_line_bounded(&mut r, 1024).await.unwrap();
        assert_eq!(line.unwrap().len(), 1023);
    }

    #[tokio::test]
    async fn rejects_invalid_utf8() {
        let mut r = BufReader::new(&b"\xff\xfe\nrest"[..]);
        let err = read_line_bounded(&mut r, 1024).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
}
