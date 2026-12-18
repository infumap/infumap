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

use crate::query_configuration::QueryProfileCollection;

use argon2::{
  Argon2,
  password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use infusdk::{db::kv_store::JsonLogSerializable, util::json};
use serde_json::{Map, Number, Value};

pub const ROOT_USER_NAME: &'static str = "root";

const ALL_JSON_FIELDS: [&'static str; 14] = [
  "__recordType",
  "id",
  "username",
  "passwordHash",
  "passwordSalt",
  "totpSecret",
  "homePageId",
  "defaultPageWidthBl",
  "defaultPageNaturalAspect",
  "objectEncryptionKey",
  "trashPageId",
  "dockPageId",
  "queriesPageId",
  "queryProfiles",
];

pub struct User {
  pub id: Uid,
  pub username: Uid,
  pub password_hash: String,
  pub password_salt: String,
  pub totp_secret: Option<String>,
  pub home_page_id: Uid,
  pub trash_page_id: Uid,
  pub dock_page_id: Uid,
  pub queries_page_id: Uid,
  pub default_page_width_bl: i64,
  pub default_page_natural_aspect: f64,
  pub object_encryption_key: String,
  pub query_profiles: Option<QueryProfileCollection>,
}

impl User {
  pub fn hash_password(password: &str) -> InfuResult<String> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    Ok(
      argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| format!("Could not hash password using Argon2id: {}", e))?
        .to_string(),
    )
  }

  pub fn verify_password(password_hash: &str, password: &str) -> InfuResult<bool> {
    let parsed = PasswordHash::new(password_hash)
      .map_err(|e| format!("Stored Argon2 password hash could not be parsed: {}", e))?;
    Ok(Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
  }
}

impl Clone for User {
  fn clone(&self) -> Self {
    Self {
      id: self.id.clone(),
      username: self.username.clone(),
      password_hash: self.password_hash.clone(),
      password_salt: self.password_salt.clone(),
      totp_secret: self.totp_secret.clone(),
      home_page_id: self.home_page_id.clone(),
      trash_page_id: self.trash_page_id.clone(),
      dock_page_id: self.dock_page_id.clone(),
      queries_page_id: self.queries_page_id.clone(),
      default_page_width_bl: self.default_page_width_bl,
      default_page_natural_aspect: self.default_page_natural_aspect,
      object_encryption_key: self.object_encryption_key.clone(),
      query_profiles: self.query_profiles.clone(),
    }
  }
}

// Older account logs can contain a reviewer note. Strip only that retired
// field on replay so other unknown profile fields still fail validation.
fn read_query_profiles(value: &Value) -> serde_json::Result<QueryProfileCollection> {
  let mut collection = value.clone();
  if let Some(preferences) = collection.get_mut("preferences").and_then(Value::as_object_mut) {
    preferences.remove("privacyPreferences");
  }
  serde_json::from_value(collection)
}

impl JsonLogSerializable<User> for User {
  fn value_type_identifier() -> &'static str {
    "user"
  }

  fn get_id(&self) -> &String {
    &self.id
  }

  fn to_json(&self) -> InfuResult<Map<String, Value>> {
    let mut result = Map::new();
    result.insert(String::from("__recordType"), Value::String(String::from("entry")));
    result.insert(String::from("id"), Value::String(self.id.clone()));
    result.insert(String::from("username"), Value::String(self.username.clone()));
    result.insert(String::from("passwordHash"), Value::String(self.password_hash.clone()));
    result.insert(String::from("passwordSalt"), Value::String(self.password_salt.clone()));
    if let Some(totp_secret) = &self.totp_secret {
      result.insert(String::from("totpSecret"), Value::String(totp_secret.clone()));
    }
    result.insert(String::from("homePageId"), Value::String(self.home_page_id.clone()));
    result.insert(String::from("trashPageId"), Value::String(self.trash_page_id.clone()));
    result.insert(String::from("dockPageId"), Value::String(self.dock_page_id.clone()));
    result.insert(String::from("queriesPageId"), Value::String(self.queries_page_id.clone()));
    result.insert(String::from("defaultPageWidthBl"), Value::Number(self.default_page_width_bl.into()));
    result.insert(
      String::from("defaultPageNaturalAspect"),
      Value::Number(
        Number::from_f64(self.default_page_natural_aspect)
          .ok_or(format!("default_page_natural_aspect for user '{}' is not a number", self.id))?,
      ),
    );
    result.insert(String::from("objectEncryptionKey"), Value::String(self.object_encryption_key.clone()));
    if let Some(profiles) = &self.query_profiles {
      result.insert("queryProfiles".to_owned(), serde_json::to_value(profiles)?);
    }
    Ok(result)
  }

  fn from_json(map: &Map<String, Value>) -> InfuResult<User> {
    json::validate_map_fields(map, &ALL_JSON_FIELDS)?;
    let id = json::get_string_field(map, "id")?.ok_or("'id' field was missing in a user entry record.")?;

    Ok(User {
      query_profiles: map.get("queryProfiles").map(read_query_profiles).transpose()?,
      id: id.clone(),
      username: json::get_string_field(map, "username")?
        .ok_or(format!("'username' field was missing in an entry for user '{}'.", id))?,
      password_hash: json::get_string_field(map, "passwordHash")?
        .ok_or(format!("'passwordHash' field was missing in an entry for user '{}'.", id))?,
      password_salt: json::get_string_field(map, "passwordSalt")?
        .ok_or(format!("'passwordSalt' field was missing in an entry for user '{}'.", id))?,
      totp_secret: json::get_string_field(map, "totpSecret")?,
      home_page_id: json::get_string_field(map, "homePageId")?
        .ok_or(format!("'homePageId' field was missing in an entry for user '{}'.", id))?,
      trash_page_id: json::get_string_field(map, "trashPageId")?
        .ok_or(format!("'trashPageId' field was missing in an entry for user '{}'.", id))?,
      dock_page_id: json::get_string_field(map, "dockPageId")?
        .ok_or(format!("'dockPageId' field was missing in an entry for user '{}'.", id))?,
      queries_page_id: json::get_string_field(map, "queriesPageId")?
        .ok_or(format!("'queriesPageId' field was missing in an entry for user '{}'.", id))?,
      default_page_width_bl: json::get_integer_field(map, "defaultPageWidthBl")?
        .ok_or(format!("'defaultPageWidthBl' field was missing in an entry for user '{}'.", id))?,
      default_page_natural_aspect: json::get_float_field(map, "defaultPageNaturalAspect")?
        .ok_or(format!("'defaultPageNaturalAspect' field was missing in an entry for user '{}'.", id))?,
      object_encryption_key: json::get_string_field(map, "objectEncryptionKey")?
        .ok_or(format!("'objectEncryptionKey' was missing in entry for user '{}'.", id))?,
    })
  }

  fn create_json_update(old: &User, new: &User) -> InfuResult<Map<String, Value>> {
    if old.id != new.id {
      return Err("Attempt was made to create a User update record from instances with non-matching ids.".into());
    }
    let mut result: Map<String, Value> = Map::new();
    result.insert(String::from("__recordType"), Value::String("update".to_string()));
    result.insert(String::from("id"), Value::String(new.id.clone()));

    if old.password_hash != new.password_hash {
      result.insert(String::from("passwordHash"), Value::String(new.password_hash.to_string()));
    }
    if old.password_salt != new.password_salt {
      result.insert(String::from("passwordSalt"), Value::String(new.password_salt.to_string()));
    }
    if let Some(new_totp_secret) = &new.totp_secret {
      if match &old.totp_secret {
        Some(o) => o != new_totp_secret,
        None => true,
      } {
        result.insert(String::from("totpSecret"), Value::String(new_totp_secret.clone()));
      }
    } else {
      if old.totp_secret.is_some() {
        result.insert(String::from("totpSecret"), Value::Null);
      }
    }
    if old.home_page_id != new.home_page_id {
      result.insert(String::from("homePageId"), Value::String(new.home_page_id.to_string()));
    }
    if old.trash_page_id != new.trash_page_id {
      result.insert(String::from("trashPageId"), Value::String(new.trash_page_id.to_string()));
    }
    if old.dock_page_id != new.dock_page_id {
      result.insert(String::from("dockPageId"), Value::String(new.dock_page_id.to_string()));
    }
    if old.queries_page_id != new.queries_page_id {
      result.insert(String::from("queriesPageId"), Value::String(new.queries_page_id.to_string()));
    }
    if old.default_page_width_bl != new.default_page_width_bl {
      result.insert(String::from("defaultPageWidthBl"), Value::Number(new.default_page_width_bl.into()));
    }
    if old.default_page_natural_aspect != new.default_page_natural_aspect {
      result.insert(String::from("defaultPageNaturalAspect"), Value::Number(new.default_page_width_bl.into()));
    }
    if old.query_profiles != new.query_profiles {
      result.insert("queryProfiles".to_owned(), serde_json::to_value(&new.query_profiles)?);
    }
    if old.object_encryption_key != new.object_encryption_key {
      return Err(
        format!("Attempt was made to update object encryption key for item '{}', but this is not allowed.", old.id)
          .into(),
      );
    }
    Ok(result)
  }

  fn apply_json_update(&mut self, map: &Map<String, Value>) -> InfuResult<()> {
    json::validate_map_fields(map, &ALL_JSON_FIELDS)?;
    if let Some(u) = json::get_string_field(map, "username")? {
      self.username = u;
    }
    if let Some(u) = json::get_string_field(map, "passwordHash")? {
      self.password_hash = u;
    }
    if let Some(u) = json::get_string_field(map, "passwordSalt")? {
      self.password_salt = u;
    }
    if let Some(_) = map.get("totpSecret") {
      self.totp_secret = json::get_string_field(map, "totpSecret")?;
    }
    if let Some(u) = json::get_string_field(map, "homePageId")? {
      self.home_page_id = u;
    }
    if let Some(u) = json::get_string_field(map, "trashPageId")? {
      self.trash_page_id = u;
    }
    if let Some(u) = json::get_string_field(map, "dockPageId")? {
      self.dock_page_id = u;
    }
    if let Some(u) = json::get_string_field(map, "queriesPageId")? {
      self.queries_page_id = u;
    }
    if let Some(u) = json::get_integer_field(map, "defaultPageWidthBl")? {
      self.default_page_width_bl = u;
    }
    if let Some(u) = json::get_float_field(map, "defaultPageNaturalAspect")? {
      self.default_page_natural_aspect = u;
    }
    if let Some(value) = map.get("queryProfiles") {
      self.query_profiles = if value.is_null() { None } else { Some(read_query_profiles(value)?) };
    }
    if let Some(_) = json::get_string_field(map, "objectEncryptionKey")? {
      return Err(format!("Encountered an update record for user '{}' with an object encryption key specified, but this is not allowed.", self.id).into());
    }
    Ok(())
  }
}
