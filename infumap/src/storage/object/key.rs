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

use std::fmt;
use std::str::FromStr;

use infusdk::item::{Item, ItemType, is_data_item_type};
use infusdk::util::infu::{InfuError, InfuResult};
use infusdk::util::uid::{Uid, is_uid};

/// The canonical name includes the owner. On disk the user directory supplies that part.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ObjectKey {
  owner_id: Uid,
  item_id: Uid,
  version_id: Option<u32>,
}

impl ObjectKey {
  /// Bare IDs also come from upload requests. Parsing a suffix here would let an ordinary file name a transcript.
  pub fn new(owner_id: &str, item_id: &str, version_id: Option<u32>) -> InfuResult<Self> {
    let key = Self { owner_id: owner_id.to_owned(), item_id: item_id.to_owned(), version_id };
    key.validate()?;
    Ok(key)
  }

  pub(super) fn validate(&self) -> InfuResult<()> {
    if !is_uid(&self.owner_id) || !is_uid(&self.item_id) || self.version_id == Some(0) {
      return Err(format!("Invalid object key '{self}'.").into());
    }
    Ok(())
  }

  pub fn owner_id(&self) -> &Uid {
    &self.owner_id
  }

  pub fn item_id(&self) -> &Uid {
    &self.item_id
  }

  pub fn version_id(&self) -> Option<u32> {
    self.version_id
  }

  pub fn is_versioned(&self) -> bool {
    self.version_id.is_some()
  }

  pub fn local_filename(&self) -> String {
    match self.version_id {
      Some(version) => format!("{}_{version}", self.item_id),
      None => self.item_id.clone(),
    }
  }

  pub fn from_local_entry(owner_id: &str, subdir: &str, filename: &str) -> InfuResult<Self> {
    let key = Self::from_local_filename(owner_id, filename)?;
    if subdir != &key.item_id[..2] {
      return Err(format!("Object '{key}' is in the wrong subdirectory '{subdir}'.").into());
    }
    Ok(key)
  }

  fn from_local_filename(owner_id: &str, filename: &str) -> InfuResult<Self> {
    let invalid = || format!("Invalid object key '{owner_id}_{filename}'.");
    let (item_id, version_id) = match filename.split_once('_') {
      None => (filename, None),
      Some((item_id, suffix)) => {
        // An alternate spelling would cause a listed object to be read back under a different name.
        let version = suffix.parse::<u32>().map_err(|_| invalid())?;
        if version.to_string() != suffix {
          return Err(invalid().into());
        }
        (item_id, Some(version))
      }
    };
    Self::new(owner_id, item_id, version_id)
  }
}

impl fmt::Display for ObjectKey {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{}_{}", self.owner_id, self.local_filename())
  }
}

impl FromStr for ObjectKey {
  type Err = InfuError;

  fn from_str(name: &str) -> InfuResult<Self> {
    let (owner_id, filename) = name.split_once('_').ok_or_else(|| format!("Invalid object key '{name}'."))?;
    Self::from_local_filename(owner_id, filename)
  }
}

/// Moving an item to the trash leaves its objects referenced until permanent deletion.
pub fn object_refs(item: &Item) -> impl Iterator<Item = ObjectKey> {
  let version_id = if item.item_type == ItemType::Search { item.object_version_id } else { None };
  (is_data_item_type(item.item_type) || version_id.is_some())
    .then(|| ObjectKey { owner_id: item.owner_id.clone(), item_id: item.id.clone(), version_id })
    .into_iter()
}

#[cfg(test)]
mod tests {
  use super::*;
  use infusdk::util::uid::new_uid;

  const OWNER: &str = "0123456789abcdef0123456789abcdef";
  const ITEM: &str = "abcdef0123456789abcdef0123456789";

  #[test]
  fn original_and_versioned_names_round_trip_in_both_stores() {
    for (suffix, version_id) in [("", None), ("_1", Some(1)), ("_4294967295", Some(u32::MAX))] {
      let local = format!("{ITEM}{suffix}");
      let canonical = format!("{OWNER}_{local}");
      let key = ObjectKey { owner_id: OWNER.to_owned(), item_id: ITEM.to_owned(), version_id };
      assert_eq!(key.local_filename(), local);
      assert_eq!(key.to_string(), canonical);
      assert_eq!(ObjectKey::from_local_filename(OWNER, &local).unwrap(), key);
      assert_eq!(canonical.parse::<ObjectKey>().unwrap(), key);
    }
  }

  #[test]
  fn rejects_malformed_ids_and_noncanonical_versions() {
    assert!(ObjectKey::new(OWNER, ITEM, Some(0)).is_err());
    assert!(ObjectKey::new(OWNER, &format!("{ITEM}_1"), None).is_err());
    assert!(ObjectKey::new(&format!("{OWNER}_1"), ITEM, Some(1)).is_err());
    for bad_id in ["", "ab", "z123456789abcdef0123456789abcdef", "0123456789abcdef0123456789abcdef0"] {
      assert!(format!("{bad_id}_{ITEM}").parse::<ObjectKey>().is_err());
      assert!(format!("{OWNER}_{bad_id}_1").parse::<ObjectKey>().is_err());
    }
    assert!(OWNER.parse::<ObjectKey>().is_err());
    for suffix in ["", "0", "01", "-1", "+1", "1 ", " 1", "1.0", "1_2", "4294967296", "x"] {
      let local = format!("{ITEM}_{suffix}");
      assert!(ObjectKey::from_local_filename(OWNER, &local).is_err(), "{local}");
      assert!(format!("{OWNER}_{local}").parse::<ObjectKey>().is_err(), "{local}");
    }
  }

  #[test]
  fn only_data_items_own_originals_including_attachments() {
    let mut item = Item::new_placeholder(&new_uid(), vec![128]);
    item.owner_id = OWNER.to_owned();
    item.id = ITEM.to_owned();
    let original = format!("{OWNER}_{ITEM}").parse::<ObjectKey>().unwrap();
    for kind in [ItemType::File, ItemType::Text, ItemType::Image] {
      item.item_type = kind;
      assert!(object_refs(&item).eq([original.clone()]));
    }
    for kind in [ItemType::Search, ItemType::Link, ItemType::Note, ItemType::Work] {
      item.item_type = kind;
      assert_eq!(object_refs(&item).count(), 0);
    }
  }
}
