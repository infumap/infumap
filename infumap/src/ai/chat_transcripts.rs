use std::io::ErrorKind;
use std::path::PathBuf;

use infusdk::util::infu::InfuResult;
use infusdk::util::uid::is_uid;
use tokio::fs;

use crate::util::fs::expand_tilde;

pub fn transcript_path(data_dir: &str, user_id: &str, query_item_id: &str) -> InfuResult<PathBuf> {
  if !is_uid(user_id) || !is_uid(query_item_id) {
    return Err(format!("Invalid transcript id '{}' for user '{}'.", query_item_id, user_id).into());
  }
  let mut path = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  path.push(format!("user_{user_id}"));
  path.push("chats");
  path.push(format!("{query_item_id}.chat"));
  Ok(path)
}

pub async fn read_transcript_bytes(data_dir: &str, user_id: &str, query_item_id: &str) -> InfuResult<Vec<u8>> {
  match fs::read(transcript_path(data_dir, user_id, query_item_id)?).await {
    Ok(mut bytes) => {
      // An append may be in flight. As with the authoritative reader, only complete JSONL records are visible.
      bytes.truncate(bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1));
      Ok(bytes)
    }
    Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
    Err(error) => Err(error.into()),
  }
}
