// Copyright (C) The Infumap Authors
// This file is part of Infumap.
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as
// published by the Free Software Foundation, either version 3 of the
// License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! A zip archive written front to back, for streaming: each entry's header and data can be sent as soon as the entry
//! is added, and the central directory at the end.
//!
//! Entries are stored, not compressed. Page exports are mostly photos, videos and PDFs, which deflate does not shrink,
//! and storing keeps this small enough to write here rather than take a zip crate. Zip64 records are written only when
//! a size, offset or count needs them, as an export of a photo page can pass 4 GB.

use time::OffsetDateTime;

const LOCAL_HEADER_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_HEADER_SIGNATURE: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0606_4b50;
const ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const EXTENDED_TIMESTAMP_EXTRA_ID: u16 = 0x5455;
const VERSION_NEEDED: u16 = 20;
const VERSION_NEEDED_ZIP64: u16 = 45;
/// Made by Unix (3), so the external attributes below are read as Unix permissions.
const VERSION_MADE_BY: u16 = (3 << 8) | VERSION_NEEDED_ZIP64;
/// File names are UTF-8.
const FLAG_UTF8: u16 = 0x0800;
const METHOD_STORED: u16 = 0;
/// A regular file, rw-r--r--.
const EXTERNAL_ATTRIBUTES: u32 = 0o100644 << 16;

struct CentralEntry {
  name: Vec<u8>,
  modified: i64,
  crc: u32,
  size: u64,
  offset: u64,
}

pub struct ZipWriter {
  offset: u64,
  entries: Vec<CentralEntry>,
  /// Sizes and offsets from this on are written as zip64. The format's limit, lowered by tests to reach those paths.
  zip64_from: u64,
  /// Entry counts from this on need a zip64 end record.
  zip64_entries_from: usize,
}

impl ZipWriter {
  pub fn new() -> ZipWriter {
    ZipWriter { offset: 0, entries: Vec::new(), zip64_from: u32::MAX as u64, zip64_entries_from: u16::MAX as usize }
  }

  /// The local header for an entry holding `data`, modified at `modified` (Unix seconds). The caller writes it, then
  /// `data`, before adding the next entry.
  pub fn add(&mut self, name: &str, modified: i64, data: &[u8]) -> Vec<u8> {
    let crc = crc32fast::hash(data);
    let size = data.len() as u64;
    let zip64 = size >= self.zip64_from;
    let mut extra = Vec::new();
    if zip64 {
      // In a local header the zip64 record holds both sizes, whichever overflowed.
      put_u16(&mut extra, ZIP64_EXTRA_ID);
      put_u16(&mut extra, 16);
      put_u64(&mut extra, size);
      put_u64(&mut extra, size);
    }
    put_extended_timestamp(&mut extra, modified);
    let (time, date) = dos_time(modified);
    let mut header = Vec::with_capacity(30 + name.len() + extra.len());
    put_u32(&mut header, LOCAL_HEADER_SIGNATURE);
    put_u16(&mut header, if zip64 { VERSION_NEEDED_ZIP64 } else { VERSION_NEEDED });
    put_u16(&mut header, FLAG_UTF8);
    put_u16(&mut header, METHOD_STORED);
    put_u16(&mut header, time);
    put_u16(&mut header, date);
    put_u32(&mut header, crc);
    let size32 = if zip64 { u32::MAX } else { size as u32 };
    put_u32(&mut header, size32);
    put_u32(&mut header, size32);
    put_u16(&mut header, name.len() as u16);
    put_u16(&mut header, extra.len() as u16);
    header.extend_from_slice(name.as_bytes());
    header.extend_from_slice(&extra);
    self.entries.push(CentralEntry { name: name.as_bytes().to_vec(), modified, crc, size, offset: self.offset });
    self.offset += header.len() as u64 + size;
    header
  }

  /// The central directory and end records, which close the archive.
  pub fn finish(self) -> Vec<u8> {
    let mut out = Vec::new();
    let directory_offset = self.offset;
    for entry in &self.entries {
      let large_size = entry.size >= self.zip64_from;
      let large_offset = entry.offset >= self.zip64_from;
      let mut extra = Vec::new();
      if large_size || large_offset {
        // In the central directory the zip64 record holds only the fields that overflowed, in this order.
        let mut fields = Vec::new();
        if large_size {
          put_u64(&mut fields, entry.size);
          put_u64(&mut fields, entry.size);
        }
        if large_offset {
          put_u64(&mut fields, entry.offset);
        }
        put_u16(&mut extra, ZIP64_EXTRA_ID);
        put_u16(&mut extra, fields.len() as u16);
        extra.extend_from_slice(&fields);
      }
      put_extended_timestamp(&mut extra, entry.modified);
      let (time, date) = dos_time(entry.modified);
      put_u32(&mut out, CENTRAL_HEADER_SIGNATURE);
      put_u16(&mut out, VERSION_MADE_BY);
      put_u16(&mut out, if large_size || large_offset { VERSION_NEEDED_ZIP64 } else { VERSION_NEEDED });
      put_u16(&mut out, FLAG_UTF8);
      put_u16(&mut out, METHOD_STORED);
      put_u16(&mut out, time);
      put_u16(&mut out, date);
      put_u32(&mut out, entry.crc);
      let size32 = if large_size { u32::MAX } else { entry.size as u32 };
      put_u32(&mut out, size32);
      put_u32(&mut out, size32);
      put_u16(&mut out, entry.name.len() as u16);
      put_u16(&mut out, extra.len() as u16);
      put_u16(&mut out, 0); // comment length
      put_u16(&mut out, 0); // disk number
      put_u16(&mut out, 0); // internal attributes
      put_u32(&mut out, EXTERNAL_ATTRIBUTES);
      put_u32(&mut out, if large_offset { u32::MAX } else { entry.offset as u32 });
      out.extend_from_slice(&entry.name);
      out.extend_from_slice(&extra);
    }
    let directory_size = out.len() as u64;
    let count = self.entries.len();
    let zip64 =
      count >= self.zip64_entries_from || directory_size >= self.zip64_from || directory_offset >= self.zip64_from;
    if zip64 {
      let record_offset = directory_offset + directory_size;
      put_u32(&mut out, ZIP64_END_OF_CENTRAL_DIRECTORY_SIGNATURE);
      put_u64(&mut out, 44); // size of the rest of this record
      put_u16(&mut out, VERSION_MADE_BY);
      put_u16(&mut out, VERSION_NEEDED_ZIP64);
      put_u32(&mut out, 0); // this disk
      put_u32(&mut out, 0); // disk holding the directory
      put_u64(&mut out, count as u64);
      put_u64(&mut out, count as u64);
      put_u64(&mut out, directory_size);
      put_u64(&mut out, directory_offset);
      put_u32(&mut out, ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR_SIGNATURE);
      put_u32(&mut out, 0); // disk holding the zip64 end record
      put_u64(&mut out, record_offset);
      put_u32(&mut out, 1); // total disks
    }
    put_u32(&mut out, END_OF_CENTRAL_DIRECTORY_SIGNATURE);
    put_u16(&mut out, 0); // this disk
    put_u16(&mut out, 0); // disk holding the directory
    let count16 = if zip64 { u16::MAX } else { count as u16 };
    put_u16(&mut out, count16);
    put_u16(&mut out, count16);
    put_u32(&mut out, if zip64 { u32::MAX } else { directory_size as u32 });
    put_u32(&mut out, if zip64 { u32::MAX } else { directory_offset as u32 });
    put_u16(&mut out, 0); // comment length
    out
  }
}

/// The modification time as Unix seconds, which unzip tools prefer to the DOS fields: those have no time zone and
/// two-second steps.
fn put_extended_timestamp(extra: &mut Vec<u8>, modified: i64) {
  put_u16(extra, EXTENDED_TIMESTAMP_EXTRA_ID);
  put_u16(extra, 5);
  extra.push(1); // modification time present
  put_u32(extra, modified.clamp(0, u32::MAX as i64) as u32);
}

/// DOS time and date fields, in UTC, clamped to the years they can hold (1980 to 2107).
fn dos_time(unix_seconds: i64) -> (u16, u16) {
  let Ok(t) = OffsetDateTime::from_unix_timestamp(unix_seconds) else { return (0, (1 << 5) | 1) };
  let year = t.year();
  if year < 1980 {
    return (0, (1 << 5) | 1);
  }
  if year > 2107 {
    return ((23 << 11) | (59 << 5) | 29, (127 << 9) | (12 << 5) | 31);
  }
  let time = ((t.hour() as u16) << 11) | ((t.minute() as u16) << 5) | (t.second() as u16 / 2);
  let date = (((year - 1980) as u16) << 9) | ((u8::from(t.month()) as u16) << 5) | t.day() as u16;
  (time, date)
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
  out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
  out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
  out.extend_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
  use super::*;

  fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(data[at..at + 2].try_into().unwrap())
  }

  fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
  }

  fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
  }

  fn archive(mut writer: ZipWriter, entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in entries {
      out.extend(writer.add(name, 1_700_000_000, data));
      out.extend_from_slice(data);
    }
    out.extend(writer.finish());
    out
  }

  /// Reads the archive back as a reader would: from the end record to the central directory, from each central
  /// header to its local header, checking every recorded size, offset and checksum against the data.
  fn read_back(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
    let end = zip.len() - 22;
    assert_eq!(u32_at(zip, end), END_OF_CENTRAL_DIRECTORY_SIGNATURE);
    let (mut count, mut directory_size, mut directory_offset) =
      (u16_at(zip, end + 10) as u64, u32_at(zip, end + 12) as u64, u32_at(zip, end + 16) as u64);
    if directory_offset == u32::MAX as u64 {
      let locator = end - 20;
      assert_eq!(u32_at(zip, locator), ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR_SIGNATURE);
      let record = u64_at(zip, locator + 8) as usize;
      assert_eq!(u32_at(zip, record), ZIP64_END_OF_CENTRAL_DIRECTORY_SIGNATURE);
      count = u64_at(zip, record + 32);
      directory_size = u64_at(zip, record + 40);
      directory_offset = u64_at(zip, record + 48);
      assert_eq!(directory_offset + directory_size, record as u64);
    } else {
      assert_eq!(directory_offset + directory_size, end as u64);
    }
    let mut at = directory_offset as usize;
    let mut result = Vec::new();
    for _ in 0..count {
      assert_eq!(u32_at(zip, at), CENTRAL_HEADER_SIGNATURE);
      let crc = u32_at(zip, at + 16);
      let mut size = u32_at(zip, at + 24) as u64;
      let name_len = u16_at(zip, at + 28) as usize;
      let extra_len = u16_at(zip, at + 30) as usize;
      let mut offset = u32_at(zip, at + 42) as u64;
      let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).unwrap();
      let extra = &zip[at + 46 + name_len..at + 46 + name_len + extra_len];
      if u16_at(extra, 0) == ZIP64_EXTRA_ID {
        let mut field = 4;
        if size == u32::MAX as u64 {
          size = u64_at(extra, field);
          assert_eq!(u64_at(extra, field + 8), size);
          field += 16;
        }
        if offset == u32::MAX as u64 {
          offset = u64_at(extra, field);
        }
      }
      let local = offset as usize;
      assert_eq!(u32_at(zip, local), LOCAL_HEADER_SIGNATURE);
      assert_eq!(u32_at(zip, local + 14), crc);
      let local_name_len = u16_at(zip, local + 26) as usize;
      let local_extra_len = u16_at(zip, local + 28) as usize;
      assert_eq!(&zip[local + 30..local + 30 + local_name_len], name.as_bytes());
      if u32_at(zip, local + 22) == u32::MAX {
        assert_eq!(u64_at(zip, local + 30 + local_name_len + 4), size);
      } else {
        assert_eq!(u32_at(zip, local + 22) as u64, size);
      }
      let data_start = local + 30 + local_name_len + local_extra_len;
      let data = zip[data_start..data_start + size as usize].to_vec();
      assert_eq!(crc32fast::hash(&data), crc);
      result.push((name, data));
      at += 46 + name_len + extra_len;
    }
    assert_eq!(at as u64, directory_offset + directory_size);
    result
  }

  #[test]
  fn entries_read_back() {
    let zip = archive(ZipWriter::new(), &[("Photos/a.jpg", b"jpeg bytes"), ("Photos/ü.md", b""), ("Photos/b", b"x")]);
    let entries = read_back(&zip);
    assert_eq!(
      entries,
      vec![
        ("Photos/a.jpg".to_owned(), b"jpeg bytes".to_vec()),
        ("Photos/ü.md".to_owned(), Vec::new()),
        ("Photos/b".to_owned(), b"x".to_vec()),
      ]
    );
  }

  #[test]
  fn zip64_records_read_back() {
    let mut writer = ZipWriter::new();
    writer.zip64_from = 8;
    writer.zip64_entries_from = 2;
    let zip = archive(writer, &[("small", b"abc"), ("large", b"0123456789"), ("after", b"later")]);
    let entries = read_back(&zip);
    assert_eq!(entries.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), vec!["small", "large", "after"]);
    assert_eq!(entries[1].1, b"0123456789");
  }

  #[test]
  fn dos_times() {
    // 2023-11-14 22:13:20 UTC.
    assert_eq!(dos_time(1_700_000_000), ((22 << 11) | (13 << 5) | 10, (43 << 9) | (11 << 5) | 14));
    assert_eq!(dos_time(0), (0, (1 << 5) | 1));
  }
}
