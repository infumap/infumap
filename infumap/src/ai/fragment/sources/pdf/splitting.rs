use super::super::normalized_text;
use super::rendering::section_heading;
use super::types::PdfFragmentBlock;
use super::{
  PDF_FRAGMENT_HARD_LIMIT_CHARS, PDF_FRAGMENT_HARD_LIMIT_TOKENS, PDF_FRAGMENT_SOFT_LIMIT_CHARS,
  PDF_FRAGMENT_SOFT_LIMIT_TOKENS,
};

const FRAGMENT_TOKEN_ESTIMATE_CHARS_PER_TOKEN: usize = 4;

pub(super) fn split_pdf_block_text(text: &str) -> Vec<String> {
  let text = text.trim();
  if text.is_empty() {
    return vec![];
  }
  if text.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS
    && estimate_fragment_token_count(text) <= PDF_FRAGMENT_HARD_LIMIT_TOKENS
  {
    return vec![text.to_owned()];
  }

  let sentences = split_text_into_sentences(text);
  if sentences.len() <= 1 {
    return split_text_by_words(
      text,
      PDF_FRAGMENT_SOFT_LIMIT_CHARS,
      PDF_FRAGMENT_HARD_LIMIT_CHARS,
      PDF_FRAGMENT_SOFT_LIMIT_TOKENS,
      PDF_FRAGMENT_HARD_LIMIT_TOKENS,
    );
  }

  let mut out = Vec::new();
  let mut current = String::new();

  for sentence in sentences {
    if sentence.len() > PDF_FRAGMENT_HARD_LIMIT_CHARS
      || estimate_fragment_token_count(&sentence) > PDF_FRAGMENT_HARD_LIMIT_TOKENS
    {
      if !current.is_empty() {
        out.push(current);
        current = String::new();
      }
      out.extend(split_text_by_words(
        &sentence,
        PDF_FRAGMENT_SOFT_LIMIT_CHARS,
        PDF_FRAGMENT_HARD_LIMIT_CHARS,
        PDF_FRAGMENT_SOFT_LIMIT_TOKENS,
        PDF_FRAGMENT_HARD_LIMIT_TOKENS,
      ));
      continue;
    }

    if current.is_empty() {
      current = sentence;
      continue;
    }

    let candidate = format!("{current} {sentence}");
    if candidate.len() > PDF_FRAGMENT_SOFT_LIMIT_CHARS
      || estimate_fragment_token_count(&candidate) > PDF_FRAGMENT_SOFT_LIMIT_TOKENS
    {
      out.push(current);
      current = sentence;
    } else {
      current.push(' ');
      current.push_str(&sentence);
    }
  }

  if !current.is_empty() {
    out.push(current);
  }

  out
}

fn split_text_into_sentences(text: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut current = String::new();
  let chars = text.chars().collect::<Vec<char>>();

  for (index, ch) in chars.iter().enumerate() {
    current.push(*ch);
    let next_char = chars.get(index + 1).copied();
    if matches!(ch, '.' | '!' | '?' | ';') && next_char.map(|next| next.is_whitespace()).unwrap_or(true) {
      if let Some(normalized) = normalized_text(Some(current.as_str())) {
        out.push(normalized);
      }
      current.clear();
    }
  }

  if let Some(normalized) = normalized_text(Some(current.as_str())) {
    out.push(normalized);
  }

  out
}

fn split_text_by_words(
  text: &str,
  soft_limit_chars: usize,
  hard_limit_chars: usize,
  soft_limit_tokens: usize,
  hard_limit_tokens: usize,
) -> Vec<String> {
  let words = text.split_whitespace().collect::<Vec<&str>>();
  let mut out = Vec::new();
  let mut current = String::new();

  for word in words {
    // A single word can exceed the token limit before the byte limit.
    // Both limits apply even when there is no whitespace to split on.
    if word.len() > hard_limit_chars || estimate_fragment_token_count(word) > hard_limit_tokens {
      if !current.is_empty() {
        out.push(current);
        current = String::new();
      }
      let mut remaining = word;
      let limit = hard_limit_chars.min(hard_limit_tokens * FRAGMENT_TOKEN_ESTIMATE_CHARS_PER_TOKEN);
      while remaining.len() > limit {
        let split_at = remaining.floor_char_boundary(limit);
        out.push(remaining[..split_at].to_owned());
        remaining = &remaining[split_at..];
      }
      if !remaining.is_empty() {
        current = remaining.to_owned();
      }
      continue;
    }

    if current.is_empty() {
      current.push_str(word);
      continue;
    }

    let candidate = format!("{current} {word}");
    if candidate.len() > soft_limit_chars || estimate_fragment_token_count(&candidate) > soft_limit_tokens {
      out.push(current);
      current = word.to_owned();
    } else {
      current.push(' ');
      current.push_str(word);
    }
  }

  if !current.is_empty() {
    out.push(current);
  }

  out
}

pub(super) fn estimate_fragment_token_count(text: &str) -> usize {
  let char_based = text.chars().count().div_ceil(FRAGMENT_TOKEN_ESTIMATE_CHARS_PER_TOKEN);
  let word_based = text.split_whitespace().count();
  char_based.max(word_based)
}

// Structured fragments keep their own whitespace and repeat the necessary
// context on each slice. Include that context in both limits before splitting.
pub(super) struct StructuredFragments {
  page_number: usize,
  heading: String,
  pub(super) blocks: Vec<PdfFragmentBlock>,
}

impl StructuredFragments {
  pub(super) fn new(page_number: usize, headings: &[String]) -> Self {
    let mut result = Self { page_number, heading: String::new(), blocks: Vec::new() };
    let heading = section_heading(headings);
    if !heading.is_empty() {
      let prefix = format!("{heading}\n\n");
      if result.fits(&prefix) {
        result.heading = prefix;
      } else {
        result.push("", &heading, "");
      }
    }
    result
  }

  pub(super) fn fits(&self, text: &str) -> bool {
    self.heading.len() + text.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS
      && estimate_fragment_token_count(&format!("{}{text}", self.heading)) <= PDF_FRAGMENT_HARD_LIMIT_TOKENS
  }

  pub(super) fn push(&mut self, before: &str, mut body: &str, after: &str) {
    let prefix = format!("{}{before}", self.heading);
    if prefix.len() + body.len() + after.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS {
      let text = format!("{prefix}{body}{after}");
      if estimate_fragment_token_count(&text) <= PDF_FRAGMENT_HARD_LIMIT_TOKENS {
        self.emit(text);
        return;
      }
    }
    let wrapper = format!("{prefix}{after}");
    // Budget for at least one complete UTF-8 character. An unusually
    // long section name or column label may itself need a fragment.
    if wrapper.len() + 4 > PDF_FRAGMENT_HARD_LIMIT_CHARS
      || estimate_fragment_token_count(&wrapper) >= PDF_FRAGMENT_HARD_LIMIT_TOKENS
    {
      if !self.heading.is_empty() {
        let heading = std::mem::take(&mut self.heading);
        self.emit(heading);
        self.push(before, body, after);
      } else {
        self.push("", &format!("{before}{body}{after}"), "");
      }
      return;
    }
    let bytes = PDF_FRAGMENT_HARD_LIMIT_CHARS - wrapper.len();
    let chars = PDF_FRAGMENT_HARD_LIMIT_TOKENS * FRAGMENT_TOKEN_ESTIMATE_CHARS_PER_TOKEN - wrapper.chars().count();
    let words = PDF_FRAGMENT_HARD_LIMIT_TOKENS - wrapper.split_whitespace().count();
    loop {
      let mut end = body.floor_char_boundary(bytes);
      let mut remaining_words = words;
      let mut in_word = false;
      for (n, (offset, ch)) in body[..end].char_indices().enumerate() {
        let starts_word = !in_word && !ch.is_whitespace();
        if n == chars || starts_word && remaining_words == 0 {
          end = offset;
          break;
        }
        if starts_word {
          remaining_words -= 1;
        }
        in_word = !ch.is_whitespace();
      }
      if end == body.len() {
        self.emit(format!("{prefix}{body}{after}"));
        break;
      }
      // Only cut inside a line when that line is too long by itself.
      if let Some(newline) = body[..end].rfind('\n').filter(|index| *index > 0) {
        end = newline;
      }
      self.emit(format!("{prefix}{}{after}", &body[..end]));
      body = body[end..].strip_prefix('\n').unwrap_or(&body[end..]);
      if body.is_empty() {
        break;
      }
    }
  }

  fn emit(&mut self, text: String) {
    if !text.trim().is_empty() {
      self.blocks.push(PdfFragmentBlock { page_number: self.page_number, headings: vec![], text, standalone: true });
    }
  }
}
