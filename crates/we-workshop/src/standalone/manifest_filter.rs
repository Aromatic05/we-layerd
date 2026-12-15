use std::io::{Cursor, Read};

use aes::cipher::{BlockDecrypt, KeyInit, KeyIvInit};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut};
use prost::Message;
use steam_protobuf_rs::{ContentManifestMetadata, ContentManifestPayload};

const PAYLOAD_MAGIC: u32 = 0x71F6_17D0;
const METADATA_MAGIC: u32 = 0x1F48_12BE;
const SIGNATURE_MAGIC: u32 = 0x1B81_B817;
const EOF_MAGIC: u32 = 0x32C4_15AB;
const MAX_CDN_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

/// Unpack a Steam CDN manifest response (which is normally a single-entry ZIP
/// containing the raw `.manifest` file; if already raw, returns it directly).
pub fn unpack_cdn_manifest(bytes: &[u8]) -> Result<Vec<u8>> {
    unpack_cdn_manifest_with_limit(bytes, MAX_CDN_MANIFEST_BYTES)
}

fn unpack_cdn_manifest_with_limit(bytes: &[u8], max_bytes: u64) -> Result<Vec<u8>> {
    if bytes.len() >= 4 && &bytes[..2] == b"PK" {
        let reader = Cursor::new(bytes);
        let mut archive =
            zip::ZipArchive::new(reader).context("failed to open Steam CDN manifest ZIP")?;
        if archive.is_empty() {
            bail!("Steam CDN manifest ZIP is empty");
        }
        let entry = archive
            .by_index(0)
            .context("failed to read first entry of Steam CDN manifest ZIP")?;
        let mut raw = Vec::new();
        entry
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut raw)
            .context("failed to extract raw manifest from ZIP")?;
        if raw.len() as u64 > max_bytes {
            bail!("Steam CDN manifest exceeded maximum uncompressed size of {max_bytes} bytes");
        }
        return Ok(raw);
    }
    if bytes.len() as u64 > max_bytes {
        bail!("Steam CDN manifest exceeded maximum size of {max_bytes} bytes");
    }
    Ok(bytes.to_vec())
}

fn is_safe_manifest_path(norm: &str) -> bool {
    if norm.is_empty() || norm.contains('\0') || norm.starts_with('/') {
        return false;
    }
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    let mut has_normal = false;
    for segment in norm.split('/') {
        if segment == ".." {
            return false;
        }
        if !segment.is_empty() && segment != "." {
            has_normal = true;
        }
    }
    has_normal
}

/// Filter a raw Steam `.manifest` file to only keep files whose normalized path
/// starts with `prefix` (case-insensitive, e.g. `"assets/"`).
///
/// Returns `Ok(Some((filtered_manifest_bytes, matched_file_count)))` when at least
/// one file matches, or `Ok(None)` if this depot contains no matching files.
pub fn filter_manifest_by_prefix(
    raw_manifest: &[u8],
    depot_key: &[u8; 32],
    prefix: &str,
) -> Result<Option<(Vec<u8>, usize)>> {
    let (mut payload, mut metadata) = parse_raw_manifest(raw_manifest)?;
    let encrypted = metadata.filenames_encrypted.unwrap_or(false);
    let prefix_norm = prefix.replace('\\', "/").to_ascii_lowercase();

    let mut kept = Vec::new();
    for mut mapping in payload.mappings {
        let raw_name = mapping.filename.as_deref().unwrap_or_default();
        let name = if encrypted {
            decrypt_manifest_filename(raw_name, depot_key)?
        } else {
            raw_name.to_string()
        };
        let norm = name.replace('\\', "/");
        if norm.to_ascii_lowercase().starts_with(&prefix_norm) {
            if !is_safe_manifest_path(&norm) {
                bail!("manifest contains unsafe file path: {norm}");
            }
            mapping.filename = Some(norm);
            if let Some(link) = mapping.linktarget.as_deref() {
                if !link.is_empty() {
                    let target = if encrypted {
                        decrypt_manifest_filename(link, depot_key)?
                    } else {
                        link.to_string()
                    };
                    let norm_target = target.replace('\\', "/");
                    if !is_safe_manifest_path(&norm_target) {
                        bail!("manifest contains unsafe link target: {norm_target}");
                    }
                    mapping.linktarget = Some(norm_target);
                }
            }
            kept.push(mapping);
        }
    }

    if kept.is_empty() {
        return Ok(None);
    }

    let count = kept.len();
    payload.mappings = kept;
    metadata.filenames_encrypted = Some(false);

    let encoded = encode_raw_manifest(&payload, &metadata);
    Ok(Some((encoded, count)))
}

fn parse_raw_manifest(data: &[u8]) -> Result<(ContentManifestPayload, ContentManifestMetadata)> {
    let mut cursor = 0usize;
    let mut payload = None;
    let mut metadata = None;

    while cursor < data.len() {
        let magic = read_u32(data, &mut cursor)?;
        if magic == EOF_MAGIC {
            break;
        }
        let len = read_u32(data, &mut cursor)? as usize;
        let section = data
            .get(cursor..cursor + len)
            .ok_or_else(|| anyhow!("manifest section {magic:#010x} truncated"))?;
        cursor += len;
        match magic {
            PAYLOAD_MAGIC => {
                payload = Some(
                    ContentManifestPayload::decode(section)
                        .context("failed to decode ContentManifestPayload")?,
                );
            }
            METADATA_MAGIC => {
                metadata = Some(
                    ContentManifestMetadata::decode(section)
                        .context("failed to decode ContentManifestMetadata")?,
                );
            }
            SIGNATURE_MAGIC => {}
            other => bail!("unexpected manifest section magic {other:#010x}"),
        }
    }

    match (payload, metadata) {
        (Some(p), Some(m)) => Ok((p, m)),
        _ => bail!("manifest missing payload or metadata section"),
    }
}

fn encode_raw_manifest(
    payload: &ContentManifestPayload,
    metadata: &ContentManifestMetadata,
) -> Vec<u8> {
    let payload_bytes = payload.encode_to_vec();
    let metadata_bytes = metadata.encode_to_vec();
    let mut out = Vec::with_capacity(payload_bytes.len() + metadata_bytes.len() + 20);
    out.extend_from_slice(&PAYLOAD_MAGIC.to_le_bytes());
    out.extend_from_slice(&(payload_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload_bytes);
    out.extend_from_slice(&METADATA_MAGIC.to_le_bytes());
    out.extend_from_slice(&(metadata_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&metadata_bytes);
    out.extend_from_slice(&EOF_MAGIC.to_le_bytes());
    out
}

fn read_u32(data: &[u8], cursor: &mut usize) -> Result<u32> {
    let raw = data
        .get(*cursor..*cursor + 4)
        .ok_or_else(|| anyhow!("unexpected EOF reading manifest header"))?;
    *cursor += 4;
    Ok(u32::from_le_bytes(raw.try_into().expect("4 bytes")))
}

fn decrypt_manifest_filename(encoded: &str, key: &[u8; 32]) -> Result<String> {
    let cleaned: String = encoded
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let blob = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .context("invalid base64 in encrypted manifest filename")?;
    if blob.len() < 32 {
        bail!("encrypted manifest filename too short");
    }
    let mut iv: [u8; 16] = blob[..16].try_into().expect("16-byte IV");
    let ecb = aes::Aes256::new_from_slice(key).expect("32-byte key");
    ecb.decrypt_block((&mut iv).into());

    let mut ciphertext = blob[16..].to_vec();
    let plain = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, &iv)
        .expect("32-byte key + 16-byte iv")
        .decrypt_padded_mut::<Pkcs7>(&mut ciphertext)
        .map_err(|_| anyhow!("failed to decrypt manifest filename with depot key"))?;

    let trimmed = match plain.iter().position(|&b| b == 0) {
        Some(pos) => &plain[..pos],
        None => plain,
    };
    Ok(String::from_utf8_lossy(trimmed).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncrypt;
    use cbc::cipher::BlockEncryptMut;
    use steam_protobuf_rs::content_manifest_payload::FileMapping;

    fn encrypt_name(name: &str, key: &[u8; 32]) -> String {
        let mut plain = name.as_bytes().to_vec();
        plain.push(0);
        let iv = [0x11u8; 16];
        let encrypted = cbc::Encryptor::<aes::Aes256>::new_from_slices(key, &iv)
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(&plain);
        let mut encrypted_iv = iv;
        let ecb = aes::Aes256::new_from_slice(key).unwrap();
        ecb.encrypt_block((&mut encrypted_iv).into());
        let mut blob = encrypted_iv.to_vec();
        blob.extend_from_slice(&encrypted);
        base64::engine::general_purpose::STANDARD.encode(blob)
    }

    #[test]
    fn filters_encrypted_manifest_to_assets_prefix_only() {
        let key = [0x42u8; 32];
        let wrapped_name = encrypt_name(r"assets\shaders\common.frag", &key);
        let mid = wrapped_name.len() / 2;
        let wrapped_name = format!("{}\r\n{}", &wrapped_name[..mid], &wrapped_name[mid..]);
        let payload = ContentManifestPayload {
            mappings: vec![
                FileMapping {
                    filename: Some(wrapped_name),
                    linktarget: Some(String::new()),
                    ..Default::default()
                },
                FileMapping {
                    filename: Some(encrypt_name(r"wallpaper64.exe", &key)),
                    ..Default::default()
                },
            ],
        };
        let metadata = ContentManifestMetadata {
            depot_id: Some(431961),
            gid_manifest: Some(999),
            filenames_encrypted: Some(true),
            ..Default::default()
        };
        let raw = encode_raw_manifest(&payload, &metadata);

        let (filtered, count) = filter_manifest_by_prefix(&raw, &key, "assets/")
            .expect("filter succeeds")
            .expect("should match 1 file");
        assert_eq!(count, 1);

        let (out_payload, out_meta) = parse_raw_manifest(&filtered).expect("re-parse");
        assert_eq!(out_meta.filenames_encrypted, Some(false));
        assert_eq!(out_payload.mappings.len(), 1);
        assert_eq!(
            out_payload.mappings[0].filename.as_deref(),
            Some("assets/shaders/common.frag")
        );
    }

    #[test]
    fn rejects_manifest_path_traversal_and_oversized_zip() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let key = [0x42u8; 32];
        let payload = ContentManifestPayload {
            mappings: vec![FileMapping {
                filename: Some(r"assets\..\..\evil.dll".to_string()),
                ..Default::default()
            }],
        };
        let metadata = ContentManifestMetadata {
            depot_id: Some(431961),
            gid_manifest: Some(1000),
            filenames_encrypted: Some(false),
            ..Default::default()
        };
        let raw = encode_raw_manifest(&payload, &metadata);
        assert!(filter_manifest_by_prefix(&raw, &key, "assets/").is_err());

        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            writer
                .start_file("manifest.bin", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&vec![b'A'; 1024]).unwrap();
            writer.finish().unwrap();
        }
        let zip_bytes = buf.into_inner();
        assert!(unpack_cdn_manifest_with_limit(&zip_bytes, 512).is_err());
        assert_eq!(unpack_cdn_manifest_with_limit(&zip_bytes, 1024).unwrap().len(), 1024);
    }
}
