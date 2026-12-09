use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use bzip2_turbo::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use lz4_flex::frame::FrameDecoder as Lz4FrameDecoder;
use lzma_turbo::XzReader;
use serde::{Deserialize, Serialize};
use sevenz_turbo::ArchiveReader as SevenZReader;
use tar::Archive as TarArchive;
use zip::ZipArchive;
use zstd::stream::Decoder as ZstdDecoder;

use crate::encoding::{FilenameEncoding, decode_zip_filename};

use super::{
    ArchiveFormat, iso, native, normalize_archive_rel_path, sanitize_relative_path,
    single_file_output_name,
};

const MAX_TEXT_PREVIEW_BYTES: usize = 512 * 1024;
const MAX_IMAGE_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEX_PREVIEW_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewKind {
    Text,
    Image,
    Binary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryPreview {
    pub path: PathBuf,
    pub total_size: Option<u64>,
    pub preview_bytes: usize,
    pub truncated: bool,
    pub kind: PreviewKind,
    pub mime_type: String,
    pub text_content: Option<String>,
    pub base64_data: Option<String>,
    pub hex_dump: Option<String>,
}

pub(crate) fn read_entry_preview(
    archive_path: &Path,
    entry_path: &Path,
    password: Option<&str>,
    encoding: FilenameEncoding,
) -> Result<EntryPreview> {
    let format = ArchiveFormat::detect(archive_path)?;
    let is_image_ext = image_mime_for_path(entry_path).is_some();
    let max_bytes = if is_image_ext {
        MAX_IMAGE_PREVIEW_BYTES
    } else {
        MAX_TEXT_PREVIEW_BYTES
    };

    let (mut bytes, total_size) = match format {
        ArchiveFormat::Zip => preview_zip(archive_path, entry_path, password, encoding, max_bytes)?,
        ArchiveFormat::SevenZip => preview_7z(archive_path, entry_path, password, max_bytes)?,
        ArchiveFormat::Tar => preview_tar(
            native::open_archive_input_reader(archive_path)?.0,
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::TarGz => preview_tar(
            MultiGzDecoder::new(native::open_archive_input_reader(archive_path)?.0),
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::TarBz2 => preview_tar(
            MultiBzDecoder::new(native::open_archive_input_reader(archive_path)?.0),
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::TarXz => preview_tar(
            XzReader::new(native::open_archive_input_reader(archive_path)?.0),
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::TarZst => preview_tar(
            ZstdDecoder::new(native::open_archive_input_reader(archive_path)?.0)?,
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::TarLz4 => preview_tar(
            Lz4FrameDecoder::new(native::open_archive_input_reader(archive_path)?.0),
            entry_path,
            max_bytes,
        )?,
        ArchiveFormat::Gz => {
            let (reader, logical_path) = native::open_archive_input_reader(archive_path)?;
            preview_single_file(
                MultiGzDecoder::new(reader),
                &logical_path,
                ".gz",
                entry_path,
                max_bytes,
            )?
        }
        ArchiveFormat::Bz2 => {
            let (reader, logical_path) = native::open_archive_input_reader(archive_path)?;
            preview_single_file(
                MultiBzDecoder::new(reader),
                &logical_path,
                ".bz2",
                entry_path,
                max_bytes,
            )?
        }
        ArchiveFormat::Xz => {
            let (reader, logical_path) = native::open_archive_input_reader(archive_path)?;
            preview_single_file(
                XzReader::new(reader),
                &logical_path,
                ".xz",
                entry_path,
                max_bytes,
            )?
        }
        ArchiveFormat::Zst => {
            let (reader, logical_path) = native::open_archive_input_reader(archive_path)?;
            preview_single_file(
                ZstdDecoder::new(reader)?,
                &logical_path,
                ".zst",
                entry_path,
                max_bytes,
            )?
        }
        ArchiveFormat::Lz4 => {
            let (reader, logical_path) = native::open_archive_input_reader(archive_path)?;
            preview_single_file(
                Lz4FrameDecoder::new(reader),
                &logical_path,
                ".lz4",
                entry_path,
                max_bytes,
            )?
        }
        ArchiveFormat::Iso => {
            let resolved = native::resolve_archive_input(archive_path)?;
            let res = iso::read_iso_entry_preview(&resolved.physical_path, entry_path, max_bytes);
            resolved.cleanup();
            let (bytes, total) = res?;
            (bytes, Some(total))
        }
        ArchiveFormat::Rar => {
            bail!(
                "In-memory preview is not supported for RAR archives. Extract the file to view it."
            )
        }
        ArchiveFormat::Wim => {
            bail!("Preview is not supported for WIM metadata entries.")
        }
    };

    let over_limit = bytes.len() > max_bytes;
    if over_limit {
        bytes.truncate(max_bytes);
    }
    let truncated = over_limit || total_size.is_some_and(|total| total > bytes.len() as u64);

    if let Some(mime) = image_mime_for_path(entry_path)
        && !over_limit
    {
        if mime == "image/svg+xml" {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            return Ok(EntryPreview {
                path: entry_path.to_path_buf(),
                total_size,
                preview_bytes: bytes.len(),
                truncated,
                kind: PreviewKind::Image,
                mime_type: mime.to_string(),
                text_content: Some(text),
                base64_data: Some(encode_base64(&bytes)),
                hex_dump: None,
            });
        }
        return Ok(EntryPreview {
            path: entry_path.to_path_buf(),
            total_size,
            preview_bytes: bytes.len(),
            truncated: false,
            kind: PreviewKind::Image,
            mime_type: mime.to_string(),
            text_content: None,
            base64_data: Some(encode_base64(&bytes)),
            hex_dump: None,
        });
    }

    if is_likely_text(&bytes) {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(EntryPreview {
            path: entry_path.to_path_buf(),
            total_size,
            preview_bytes: bytes.len(),
            truncated,
            kind: PreviewKind::Text,
            mime_type: "text/plain".to_string(),
            text_content: Some(text),
            base64_data: None,
            hex_dump: None,
        });
    }

    let hex_len = bytes.len().min(MAX_HEX_PREVIEW_BYTES);
    let hex_dump = format_hex_dump(&bytes[..hex_len]);
    let hex_truncated = total_size.is_some_and(|t| t > hex_len as u64) || bytes.len() > hex_len;
    Ok(EntryPreview {
        path: entry_path.to_path_buf(),
        total_size,
        preview_bytes: hex_len,
        truncated: hex_truncated,
        kind: PreviewKind::Binary,
        mime_type: "application/octet-stream".to_string(),
        text_content: None,
        base64_data: None,
        hex_dump: Some(hex_dump),
    })
}

fn preview_zip(
    path: &Path,
    entry_path: &Path,
    password: Option<&str>,
    encoding: FilenameEncoding,
    max_bytes: usize,
) -> Result<(Vec<u8>, Option<u64>)> {
    let (reader, _) = native::open_archive_input_reader(path)?;
    let mut archive = ZipArchive::new(reader)
        .with_context(|| format!("Failed to read ZIP archive {}", path.display()))?;
    let target = normalize_archive_rel_path(entry_path);

    for index in 0..archive.len() {
        let mut entry =
            super::open_zip_entry_by_index_seek(&mut archive, index, password, path, "preview")?;
        let decoded_name = decode_zip_filename(entry.name_raw(), encoding);
        let safe_path = sanitize_relative_path(Path::new(&decoded_name));
        if normalize_archive_rel_path(&safe_path) == target {
            if entry.is_dir() {
                bail!("Cannot preview a directory entry");
            }
            let total = Some(entry.size());
            let bytes = read_bounded(&mut entry, max_bytes + 1)?;
            return Ok((bytes, total));
        }
    }

    bail!("Entry '{}' not found in ZIP archive", entry_path.display())
}

fn preview_7z(
    path: &Path,
    entry_path: &Path,
    password: Option<&str>,
    max_bytes: usize,
) -> Result<(Vec<u8>, Option<u64>)> {
    let sz_password = super::sevenz_password_from_option(password);
    let (reader, _) = native::open_archive_input_reader(path)?;
    let mut archive = SevenZReader::new(reader, sz_password)
        .map_err(|error| super::map_sevenz_password_error(path, error, "read"))?;
    let target = normalize_archive_rel_path(entry_path);
    let mut found: Option<(Vec<u8>, Option<u64>)> = None;

    archive
        .for_each_entries(|entry, reader| {
            let safe_path = sanitize_relative_path(Path::new(entry.name()));
            if normalize_archive_rel_path(&safe_path) == target {
                if entry.is_directory() {
                    return Err(std::io::Error::other("Cannot preview a directory entry").into());
                }
                let total = Some(entry.size());
                let bytes = read_bounded(reader, max_bytes + 1)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                found = Some((bytes, total));
                return Ok(false);
            }
            Ok(true)
        })
        .map_err(|error| super::map_sevenz_password_error(path, error, "preview"))?;

    found.ok_or_else(|| anyhow!("Entry '{}' not found in 7Z archive", entry_path.display()))
}

fn preview_tar<R: Read>(
    reader: R,
    entry_path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, Option<u64>)> {
    let mut archive = TarArchive::new(reader);
    let target = normalize_archive_rel_path(entry_path);

    for entry in archive.entries().context("Failed to read TAR archive")? {
        let mut entry = entry.context("Failed to read TAR entry")?;
        let safe_path = sanitize_relative_path(&entry.path().context("Invalid TAR path")?);
        if normalize_archive_rel_path(&safe_path) == target {
            if entry.header().entry_type().is_dir() {
                bail!("Cannot preview a directory entry");
            }
            let total = entry.header().size().ok();
            let bytes = read_bounded(&mut entry, max_bytes + 1)?;
            return Ok((bytes, total));
        }
    }

    bail!("Entry '{}' not found in TAR archive", entry_path.display())
}

fn preview_single_file<R: Read>(
    mut reader: R,
    logical_path: &Path,
    suffix: &str,
    entry_path: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, Option<u64>)> {
    let expected = PathBuf::from(single_file_output_name(logical_path, suffix)?);
    if normalize_archive_rel_path(&expected) != normalize_archive_rel_path(entry_path) {
        bail!("Entry '{}' not found in archive", entry_path.display());
    }
    let bytes = read_bounded(&mut reader, max_bytes + 1)?;
    Ok((bytes, None))
}

fn read_bounded(reader: &mut (impl Read + ?Sized), limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    while out.len() < limit {
        let remaining = limit - out.len();
        let to_read = remaining.min(buf.len());
        let n = reader.read(&mut buf[..to_read])?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn is_likely_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return false;
    }
    let control_count = sample
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0C | 0x08))
        .count();
    control_count * 20 <= sample.len()
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn format_hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let offset = row * 16;
        out.push_str(&format!("{offset:08x}  "));
        for i in 0..16 {
            if i == 8 {
                out.push(' ');
            }
            if let Some(byte) = chunk.get(i) {
                out.push_str(&format!("{byte:02x} "));
            } else {
                out.push_str("   ");
            }
        }
        out.push_str(" |");
        for &byte in chunk {
            let ch = if (0x20..=0x7E).contains(&byte) {
                byte as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push_str("|\n");
    }
    out
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    #[test]
    fn previews_text_and_binary_entries_in_zip() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("preview.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("src/hello.rs", opts).unwrap();
            writer
                .write_all(b"fn main() {\n    println!(\"FastZIP\");\n}\n")
                .unwrap();
            writer.start_file("bin/data.bin", opts).unwrap();
            writer
                .write_all(&[0x00, 0x01, 0x02, 0xFF, b'A', b'B'])
                .unwrap();
            writer.finish().unwrap();
        }

        let text_preview = read_entry_preview(
            &zip_path,
            Path::new("src/hello.rs"),
            None,
            FilenameEncoding::Utf8,
        )
        .unwrap();
        assert_eq!(text_preview.kind, PreviewKind::Text);
        assert!(!text_preview.truncated);
        assert!(text_preview.text_content.unwrap().contains("println!"));

        let bin_preview = read_entry_preview(
            &zip_path,
            Path::new("bin/data.bin"),
            None,
            FilenameEncoding::Utf8,
        )
        .unwrap();
        assert_eq!(bin_preview.kind, PreviewKind::Binary);
        let hex = bin_preview.hex_dump.unwrap();
        assert!(hex.contains("00 01 02 ff 41 42"));
        assert!(hex.contains("|....AB|"));
    }

    #[test]
    fn previews_7z_and_tar_gz_entries() {
        let dir = tempdir().unwrap();
        let src_file = dir.path().join("readme.txt");
        std::fs::write(&src_file, b"Hello from 7z and tar.gz!").unwrap();

        let service = crate::archive::ArchiveService::new();
        let sevenz_path = dir.path().join("sample.7z");
        service
            .compress_with_options(
                std::slice::from_ref(&src_file),
                &sevenz_path,
                crate::archive::CompressionOptions {
                    format: crate::archive::CompressionFormat::SevenZip,
                    ..Default::default()
                },
            )
            .unwrap();

        let p7z = read_entry_preview(
            &sevenz_path,
            Path::new("readme.txt"),
            None,
            FilenameEncoding::Utf8,
        )
        .unwrap();
        assert_eq!(p7z.kind, PreviewKind::Text);
        assert_eq!(
            p7z.text_content.as_deref(),
            Some("Hello from 7z and tar.gz!")
        );

        let targz_path = dir.path().join("sample.tar.gz");
        service
            .compress_with_options(
                std::slice::from_ref(&src_file),
                &targz_path,
                crate::archive::CompressionOptions {
                    format: crate::archive::CompressionFormat::TarGz,
                    ..Default::default()
                },
            )
            .unwrap();

        let ptg = read_entry_preview(
            &targz_path,
            Path::new("readme.txt"),
            None,
            FilenameEncoding::Utf8,
        )
        .unwrap();
        assert_eq!(ptg.kind, PreviewKind::Text);
        assert_eq!(
            ptg.text_content.as_deref(),
            Some("Hello from 7z and tar.gz!")
        );
    }
}
