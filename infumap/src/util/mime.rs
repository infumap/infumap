use mime_sniffer::MimeTypeSniffer;
use std::path::Path;

use crate::util::cr2::is_cr2;

const APPLICATION_OCTET_STREAM: &str = "application/octet-stream";
const TEXT_PLAIN: &str = "text/plain";

/// The MIME type of a persisted chat: a chat transcript (JSONL) in a `.chat` text item. Always set explicitly, since
/// detection would give text/plain, and the raw JSONL would then be indexed as plain text.
pub const CHAT_TRANSCRIPT_MIME_TYPE: &str = "application/x-infumap-chat";
/// The MIME type of a kept deep research run: its run log (JSONL) in a `.run` text item, shown as the run. Set
/// explicitly for the same reason as a chat's.
pub const RESEARCH_RUN_MIME_TYPE: &str = "application/x-infumap-research-run";

/// A kept chat or research run: JSONL shown as a conversation, indexed by its visible text, never as plain text.
pub fn is_transcript_mime_type(mime_type: &str) -> bool {
  mime_type == CHAT_TRANSCRIPT_MIME_TYPE || mime_type == RESEARCH_RUN_MIME_TYPE
}
pub const CR2_MIME_TYPE: &str = "image/x-canon-cr2";
pub const SVG_MIME_TYPE: &str = "image/svg+xml";

pub fn is_cr2_mime_type(mime_type: &str) -> bool {
  mime_type == CR2_MIME_TYPE
}

pub fn requires_jpeg_rendition(mime_type: &str) -> bool {
  is_heif_mime_type(mime_type) || is_cr2_mime_type(mime_type)
}

pub fn is_heif_mime_type(mime_type: &str) -> bool {
  mime_type == "image/heic"
}

pub fn is_heif_image(data: &[u8]) -> bool {
  match heifer::check_file_type(data) {
    heifer::FileTypeResult::Supported => true,
    // Generic HEIF brands do not name the codec. Keep AVIF on its existing decoder path.
    heifer::FileTypeResult::MayBe => {
      data.len() >= 12 && !matches!(infer::get(data), Some(kind) if kind.mime_type() == "image/avif")
    }
    _ => false,
  }
}

pub fn detect_mime_type(data: &[u8]) -> String {
  // CR2 begins with a TIFF header, so identify it before the generic TIFF matcher.
  if is_cr2(data) {
    return CR2_MIME_TYPE.to_owned();
  }
  if is_heif_image(data) {
    return "image/heic".to_owned();
  }
  if let Some(kind) = infer::get(data) {
    let normalized = normalized_mime_type(kind.mime_type());
    if normalized != "application/xml" {
      return normalized;
    }
  }

  if looks_like_text(data) {
    return detect_text_mime_type(data);
  }

  if let Some(sniffed) = data.sniff_mime_type() {
    let normalized = normalized_mime_type(sniffed);
    if normalized != APPLICATION_OCTET_STREAM {
      return normalized;
    }
  }

  APPLICATION_OCTET_STREAM.to_owned()
}

pub fn normalized_mime_type(raw: &str) -> String {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return APPLICATION_OCTET_STREAM.to_owned();
  }

  let lower = trimmed.to_ascii_lowercase();
  let canonical_input = match lower.as_str() {
    "application/x-gzip" => "application/gzip",
    "application/x-pdf" => "application/pdf",
    "application/x-zip-compressed" => "application/zip",
    "image/jpg" | "image/pjpeg" => "image/jpeg",
    "image/cr2" => CR2_MIME_TYPE,
    // Detection reports every HEIF brand it decodes as image/heic, so that is the one type stored for the family.
    "image/heif" => "image/heic",
    "text/x-markdown" => "text/markdown",
    "text/xml" => "application/xml",
    _ => trimmed,
  };

  match canonical_input.parse::<mime::Mime>() {
    Ok(parsed) => parsed.essence_str().to_owned(),
    Err(_) => APPLICATION_OCTET_STREAM.to_owned(),
  }
}

pub fn mime_type_from_title_extension(title: &str) -> Option<String> {
  let extension = Path::new(title.trim()).extension()?.to_str()?.to_ascii_lowercase();
  let mime_type = match extension.as_str() {
    "aac" => "audio/aac",
    "avi" => "video/x-msvideo",
    "csv" => "text/csv",
    "cr2" => CR2_MIME_TYPE,
    "gif" => "image/gif",
    "gz" => "application/gzip",
    "heic" | "heif" | "hif" => "image/heic",
    "jpeg" | "jpg" => "image/jpeg",
    "json" => "application/json",
    "m4a" => "audio/mp4",
    "m4v" | "mp4" => "video/mp4",
    "md" | "markdown" => "text/markdown",
    "mkv" => "video/x-matroska",
    "mov" | "qt" => "video/quicktime",
    "mp3" => "audio/mpeg",
    "ogg" => "audio/ogg",
    "pdf" => "application/pdf",
    "png" => "image/png",
    "svg" => SVG_MIME_TYPE,
    "txt" => "text/plain",
    "wav" => "audio/wav",
    "webm" => "video/webm",
    "webp" => "image/webp",
    "xml" => "application/xml",
    "zip" => "application/zip",
    _ => return None,
  };
  Some(mime_type.to_owned())
}

/// The usual file extension for a mime type, without the dot, for naming a file whose title has none.
pub fn extension_for_mime_type(mime_type: &str) -> Option<&'static str> {
  Some(match normalized_mime_type(mime_type).as_str() {
    "audio/aac" => "aac",
    "video/x-msvideo" => "avi",
    "text/csv" => "csv",
    CR2_MIME_TYPE => "cr2",
    "image/gif" => "gif",
    "application/gzip" => "gz",
    "image/heic" => "heic",
    "text/html" => "html",
    "image/jpeg" => "jpg",
    "application/json" => "json",
    "audio/mp4" => "m4a",
    "video/mp4" => "mp4",
    "text/markdown" => "md",
    "video/x-matroska" => "mkv",
    "video/quicktime" => "mov",
    "audio/mpeg" => "mp3",
    "audio/ogg" => "ogg",
    "application/pdf" => "pdf",
    "image/png" => "png",
    SVG_MIME_TYPE => "svg",
    "image/tiff" => "tif",
    "text/plain" => "txt",
    "audio/wav" => "wav",
    "video/webm" => "webm",
    "image/webp" => "webp",
    "application/xml" => "xml",
    "application/zip" => "zip",
    _ => return None,
  })
}

fn looks_like_text(data: &[u8]) -> bool {
  if data.is_empty() || has_text_bom(data) {
    return true;
  }

  if data.contains(&0) {
    return false;
  }

  match std::str::from_utf8(data) {
    Ok(text) => text.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\u{000C}')),
    Err(_) => false,
  }
}

fn detect_text_mime_type(data: &[u8]) -> String {
  let text = match std::str::from_utf8(trim_utf8_bom(data)) {
    Ok(text) => text.trim(),
    Err(_) => return TEXT_PLAIN.to_owned(),
  };

  if text.is_empty() {
    return TEXT_PLAIN.to_owned();
  }

  if serde_json::from_str::<serde_json::Value>(text).is_ok() {
    return "application/json".to_owned();
  }

  if looks_like_html_document(text) {
    return "text/html".to_owned();
  }

  if let Some(root_tag) = first_xml_root_tag_name(text) {
    if root_tag.eq_ignore_ascii_case("svg") {
      return SVG_MIME_TYPE.to_owned();
    }
    return "application/xml".to_owned();
  }

  TEXT_PLAIN.to_owned()
}

fn trim_utf8_bom(data: &[u8]) -> &[u8] {
  if data.starts_with(&[0xEF, 0xBB, 0xBF]) { &data[3..] } else { data }
}

fn looks_like_html_document(text: &str) -> bool {
  let lower = text.trim_start().to_ascii_lowercase();
  lower.starts_with("<!doctype html")
    || lower.starts_with("<html")
    || lower.starts_with("<head")
    || lower.starts_with("<body")
}

fn first_xml_root_tag_name(text: &str) -> Option<&str> {
  let bytes = text.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }

    if i >= bytes.len() || bytes[i] != b'<' {
      return None;
    }

    if bytes[i..].starts_with(b"<?") {
      i = skip_until(bytes, i + 2, b"?>")?;
      continue;
    }

    if bytes[i..].starts_with(b"<!--") {
      i = skip_until(bytes, i + 4, b"-->")?;
      continue;
    }

    if bytes[i..].starts_with(b"<!doctype") || bytes[i..].starts_with(b"<!DOCTYPE") {
      i = skip_until(bytes, i + 2, b">")?;
      continue;
    }

    if bytes[i..].starts_with(b"<![CDATA[") {
      return None;
    }

    i += 1;
    let start = i;
    while i < bytes.len() {
      let c = bytes[i];
      if c.is_ascii_alphanumeric() || matches!(c, b':' | b'_' | b'-' | b'.') {
        i += 1;
      } else {
        break;
      }
    }

    if start == i {
      return None;
    }

    let tag = &text[start..i];
    return Some(match tag.rsplit_once(':') {
      Some((_, local_name)) => local_name,
      None => tag,
    });
  }

  None
}

fn skip_until(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
  let remainder = bytes.get(start..)?;
  let offset = remainder.windows(needle.len()).position(|window| window == needle)?;
  Some(start + offset + needle.len())
}

fn has_text_bom(data: &[u8]) -> bool {
  data.starts_with(&[0xEF, 0xBB, 0xBF])
    || data.starts_with(&[0xFE, 0xFF])
    || data.starts_with(&[0xFF, 0xFE])
    || data.starts_with(&[0x00, 0x00, 0xFE, 0xFF])
    || data.starts_with(&[0xFF, 0xFE, 0x00, 0x00])
}
