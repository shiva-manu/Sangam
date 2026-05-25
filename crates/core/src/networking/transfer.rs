//! Raw file payload transfer over TCP.
//!
//! This module handles the byte-level mechanics of sending and receiving
//! file payloads. The higher-level protocol (sending a [`FileMetadata`]
//! header as a [`NodeMessage`] before the raw bytes) lives in the client
//! and server modules.
//!
//! # Wire format
//!
//! After the caller has already written/read the `NodeMessage` envelope
//! carrying [`FileMetadata`], the payload on the wire is simply:
//!
//! ```text
//! [raw file bytes — exactly `FileMetadata::size` bytes]
//! ```
//!
//! No additional framing is needed because the receiver knows the exact
//! byte count from the metadata.

use std::path::{Path, PathBuf};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::models::message::FileMetadata;

/// Maximum file size we'll accept (256 MB).
pub const MAX_FILE_SIZE: u64 = 256 * 1024 * 1024;

/// Read a file from disk and write its raw bytes to `writer`.
///
/// Returns the [`FileMetadata`] that describes what was written. The
/// caller is responsible for sending this metadata to the peer *before*
/// calling this function (so the peer knows how many bytes to expect).
///
/// # Errors
///
/// Returns an error if the file exceeds [`MAX_FILE_SIZE`], cannot be
/// read from disk, or the write fails.
pub async fn write_file_payload(
    writer: &mut (impl AsyncWriteExt + Unpin),
    path: &Path,
) -> std::io::Result<FileMetadata> {
    let file_bytes = tokio::fs::read(path).await?;
    let size = file_bytes.len() as u64;

    if size > MAX_FILE_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("file too large: {} bytes (max {})", size, MAX_FILE_SIZE),
        ));
    }

    let filename = sanitize_filename(
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unnamed"),
    );

    let checksum = simple_hash(&file_bytes);

    writer.write_all(&file_bytes).await?;
    writer.flush().await?;

    Ok(FileMetadata {
        filename,
        size,
        checksum,
    })
}

/// Read exactly `metadata.size` bytes from `reader`, verify the
/// checksum, and write the result to `output_dir`.
///
/// Returns the path to the saved file.
///
/// # Errors
///
/// Returns an error if the stream ends early, the checksum doesn't
/// match, or the file cannot be written to disk.
pub async fn read_file_payload(
    reader: &mut (impl AsyncReadExt + Unpin),
    metadata: &FileMetadata,
    output_dir: &Path,
) -> std::io::Result<PathBuf> {
    if metadata.size > MAX_FILE_SIZE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "file too large: {} bytes (max {})",
                metadata.size, MAX_FILE_SIZE
            ),
        ));
    }

    let mut buf = vec![0u8; metadata.size as usize];
    reader.read_exact(&mut buf).await?;

    let received_hash = simple_hash(&buf);
    if received_hash != metadata.checksum {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "checksum mismatch: expected {}, got {}",
                metadata.checksum, received_hash
            ),
        ));
    }

    let safe_name = sanitize_filename(&metadata.filename);
    let output_path = output_dir.join(&safe_name);
    tokio::fs::write(&output_path, &buf).await?;

    Ok(output_path)
}

/// Strip path-separator characters and `..` segments to prevent
/// path-traversal attacks when constructing the output path.
pub fn sanitize_filename(name: &str) -> String {
    name.replace("../", "_")
        .replace("..\\", "_")
        .replace(['/', '\\'], "_")
}

/// Fast, non-cryptographic hash used only for integrity checking.
pub fn simple_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_removes_separators() {
        assert_eq!(sanitize_filename("../../../etc/passwd"), "___etc_passwd");
        assert_eq!(sanitize_filename("normal.txt"), "normal.txt");
        assert_eq!(sanitize_filename("path/to/file.bin"), "path_to_file.bin");
    }

    #[test]
    fn simple_hash_is_deterministic() {
        let data = b"hello world";
        let h1 = simple_hash(data);
        let h2 = simple_hash(data);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 16);
    }

    #[test]
    fn simple_hash_differs_for_different_input() {
        assert_ne!(simple_hash(b"hello"), simple_hash(b"world"));
    }

    #[tokio::test]
    async fn write_and_read_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("test.bin");
        let content = b"the quick brown fox";
        tokio::fs::write(&file_path, content).await.unwrap();

        // Write payload to a Vec<u8> (implements AsyncWrite).
        let mut buf: Vec<u8> = Vec::new();
        let meta = write_file_payload(&mut buf, &file_path).await.unwrap();
        assert_eq!(meta.filename, "test.bin");
        assert_eq!(meta.size, content.len() as u64);

        // Read payload back from a &[u8] (implements AsyncRead).
        let out_dir = dir.path().join("out");
        tokio::fs::create_dir_all(&out_dir).await.unwrap();
        let saved = read_file_payload(&mut buf.as_slice(), &meta, &out_dir)
            .await
            .unwrap();
        let saved_content = tokio::fs::read(&saved).await.unwrap();
        assert_eq!(saved_content, content);
    }

    #[tokio::test]
    async fn read_rejects_checksum_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let meta = FileMetadata {
            filename: "bad.bin".to_string(),
            size: 5,
            checksum: "0000000000000000".to_string(),
        };
        let data = b"hello";
        let result = read_file_payload(&mut data.as_slice(), &meta, dir.path()).await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("checksum mismatch")
        );
    }

    #[tokio::test]
    async fn read_rejects_oversized_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let meta = FileMetadata {
            filename: "huge.bin".to_string(),
            size: MAX_FILE_SIZE + 1,
            checksum: "0".repeat(16),
        };
        // Empty reader is fine — we should bail on size before reading.
        let empty: &[u8] = &[];
        let err = read_file_payload(&mut &*empty, &meta, dir.path())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("file too large"));
    }
}
