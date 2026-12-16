/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { NOTE_INDENT_MAX_LEVEL, NoteFlags, noteFlagsWithIndentLevel, noteHasListStyle, noteIndentLevelFromFlags } from "./base/flags-item";
import { NoteInlineMark, NoteInlineMarkFlags, NoteUrl, normalizeNoteInlineMarks, normalizeNoteUrls, safeNoteLinkUrl } from "./note-item";


export type TextDocumentInlineText = {
  title: string,
  inlineMarks: Array<NoteInlineMark>,
  urls: Array<NoteUrl>,
  linkIconHints: Array<TextDocumentLinkIconHint>,
};

export type TextDocumentTextBlock = {
  kind: "paragraph" | "heading",
  title: string,
  inlineMarks: Array<NoteInlineMark>,
  urls: Array<NoteUrl>,
  linkIconHints: Array<TextDocumentLinkIconHint>,
  headingLevel: number | null,
  noteFlags: NoteFlags,
  start: number,
  end: number,
  ordinal: number,
};

export type TextDocumentTableRow = {
  cells: Array<TextDocumentInlineText>,
  start: number,
  end: number,
  ordinal: number,
};

export type TextDocumentTableAlignment = "unspecified" | "left" | "center" | "right";

export type TextDocumentTableBlock = {
  kind: "table",
  columns: Array<string>,
  alignments: Array<TextDocumentTableAlignment>,
  rows: Array<TextDocumentTableRow>,
  start: number,
  end: number,
  ordinal: number,
};

export type TextDocumentDividerBlock = {
  kind: "divider",
  start: number,
  end: number,
  ordinal: number,
};

export type TextDocumentBlock = TextDocumentTextBlock | TextDocumentTableBlock | TextDocumentDividerBlock;

type TextLine = {
  text: string,
  start: number,
  end: number,
  nextStart: number,
};

type MarkdownCodeFenceInfo = {
  tickCount: number,
  column: number,
  /** The level of the list item the fence is inside, if any. */
  listLevel: number | null,
};

type MarkdownCodeBlockParse = {
  block: TextDocumentTextBlock,
  endIndex: number,
  listLevel: number | null,
};

type MarkdownTableParse = {
  block: TextDocumentTableBlock | TextDocumentTextBlock,
  endIndex: number,
};

type MarkdownFrontMatterRawRow = {
  key: string,
  valueParts: Array<string>,
  valueMode: "scalar" | "list" | "block",
  start: number,
  end: number,
};

type RawInlineMarkSpan = {
  start: number,
  end: number,
  flags: number,
};

export type TextDocumentLinkIconHint = {
  start: number,
  end: number,
};

type InlineDelimiter = {
  marker: string,
  len: number,
  flags: number,
  outputStart: number,
};

const CHATGPT_ARTIFACT_START = "\uE200";
const CHATGPT_ARTIFACT_SEPARATOR = "\uE202";
const CHATGPT_ARTIFACT_END = "\uE201";
const CHATGPT_ARTIFACT_BODY_RE = /^(?:cite|finance)\uE202turn\d+[a-z]+\d+(?:\uE202turn\d+[a-z]+\d+)*$/;
const CHATGPT_ARTIFACT_TRIM_BEFORE = ",.;:!?)]}\"'";
const MARKDOWN_ASCII_EQUIVALENTS: { [char: string]: string } = {
  "\u2013": "-",
  "\u2014": "--",
  "\u2018": "'",
  "\u2019": "'",
  "\u201C": "\"",
  "\u201D": "\"",
  "\uE200": "",
  "\uE201": "",
  "\uE202": "",
};

function linesWithOffsets(text: string): Array<TextLine> {
  const result: Array<TextLine> = [];
  let start = 0;
  while (start < text.length) {
    let end = start;
    while (end < text.length && text[end] != "\n" && text[end] != "\r") {
      end += 1;
    }
    let nextStart = end;
    if (nextStart < text.length) {
      nextStart += text[nextStart] == "\r" && text[nextStart + 1] == "\n" ? 2 : 1;
    }
    result.push({ text: text.substring(start, end), start, end, nextStart });
    start = nextStart;
  }
  return result;
}

function headingInfo(line: string): { level: number, title: string } | null {
  const match = /^(#{1,6})\s+(.+?)\s*#*\s*$/.exec(line.trim());
  if (!match) { return null; }
  return {
    level: Math.min(match[1].length, 4),
    title: match[2].trim(),
  };
}

type MarkdownListKind = "bullet" | "numbered";

type MarkdownListContainer = {
  markerColumn: number,
  bodyColumn: number,
};

type MarkdownListMarkerInfo = {
  kind: MarkdownListKind,
  title: string,
  markerColumn: number,
  bodyColumn: number,
  indentLevel: number,
};

type MarkdownListContinuationInfo = {
  title: string,
  indentLevel: number,
};

function markdownColumnAfterChar(column: number, c: string): number {
  return c == "\t" ? column + (4 - (column % 4)) : column + 1;
}

function markdownLeadingWhitespaceInfo(line: string): { index: number, column: number } {
  let index = 0;
  let column = 0;
  while (index < line.length && (line[index] == " " || line[index] == "\t")) {
    column = markdownColumnAfterChar(column, line[index]);
    index += 1;
  }
  return { index, column };
}

function markdownColumnAfterText(text: string, start: number, end: number, column: number): number {
  for (let i = start; i < end; ++i) {
    column = markdownColumnAfterChar(column, text[i]);
  }
  return column;
}

/**
 * How far past a list item's marker a line must start to be inside the item. CommonMark asks for the item's body column,
 * so `1. a` followed by `  - b` are two lists. That is rarely what was meant (LLMs write this often, as they do `10. a`
 * followed by `   - b`), and it is costly here: numbers are computed, so the list after `b` would restart at 1 where a
 * CommonMark renderer keeps the number in the source. One space isn't enough: that is more likely sloppy alignment.
 */
const MARKDOWN_LIST_CHILD_MIN_INDENT = 2;

function markdownListLevelContaining(column: number, stack: Array<MarkdownListContainer>): number | null {
  for (let level = stack.length - 1; level >= 0; --level) {
    if (column >= stack[level].markerColumn + MARKDOWN_LIST_CHILD_MIN_INDENT) { return level; }
  }
  return null;
}

function markdownListIndentLevel(markerColumn: number, stack: Array<MarkdownListContainer>): number | null {
  if (stack.length == 0) { return markerColumn <= 3 ? 0 : null; }
  for (let level = stack.length - 1; level >= 0; --level) {
    if (markerColumn >= stack[level].markerColumn + MARKDOWN_LIST_CHILD_MIN_INDENT) {
      return Math.min(level + 1, NOTE_INDENT_MAX_LEVEL);
    }
    if (markerColumn >= stack[level].markerColumn) { return level; }
  }
  return 0;
}

function markdownListMarkerInfo(line: string, stack: Array<MarkdownListContainer>): MarkdownListMarkerInfo | null {
  const leading = markdownLeadingWhitespaceInfo(line);
  if (leading.index >= line.length) { return null; }

  let kind: MarkdownListKind | null = null;
  let markerEnd = leading.index;
  if ("-+*".includes(line[leading.index])) {
    kind = "bullet";
    markerEnd += 1;
  } else {
    const orderedMatch = /^(\d{1,9})([.)])/.exec(line.substring(leading.index));
    if (orderedMatch != null) {
      kind = "numbered";
      markerEnd += orderedMatch[0].length;
    }
  }
  if (kind == null || markerEnd >= line.length || (line[markerEnd] != " " && line[markerEnd] != "\t")) {
    return null;
  }

  let contentIndex = markerEnd;
  let contentColumn = markdownColumnAfterText(line, leading.index, markerEnd, leading.column);
  const markerWidth = contentColumn - leading.column;
  while (contentIndex < line.length && (line[contentIndex] == " " || line[contentIndex] == "\t")) {
    contentColumn = markdownColumnAfterChar(contentColumn, line[contentIndex]);
    contentIndex += 1;
  }

  const paddingWidth = contentColumn - leading.column - markerWidth;
  if (paddingWidth < 1 || paddingWidth > 4) { return null; }

  const title = line.substring(contentIndex).trim();
  if (title == "") { return null; }

  const indentLevel = markdownListIndentLevel(leading.column, stack);
  if (indentLevel == null) { return null; }

  return {
    kind,
    title,
    markerColumn: leading.column,
    bodyColumn: contentColumn,
    indentLevel,
  };
}

function markdownListContinuationInfo(line: string, stack: Array<MarkdownListContainer>): MarkdownListContinuationInfo | null {
  if (stack.length == 0) { return null; }

  const title = line.trim();
  if (title == "") { return null; }

  const leading = markdownLeadingWhitespaceInfo(line);
  for (let level = stack.length - 1; level >= 0; --level) {
    if (leading.column >= stack[level].bodyColumn) {
      return { title, indentLevel: level };
    }
  }

  return null;
}

function noteFlagsForHeadingLevel(level: number | null): NoteFlags {
  if (level == 1) { return NoteFlags.Heading1; }
  if (level == 2) { return NoteFlags.Heading2; }
  if (level == 3) { return NoteFlags.Heading3; }
  if (level != null && level >= 4) { return NoteFlags.Heading4; }
  return NoteFlags.None;
}

function isAsciiAlnum(c: string | undefined): boolean {
  return c != null && /^[A-Za-z0-9]$/.test(c);
}

function isMarkdownEscapableAsciiPunctuation(c: string | undefined): boolean {
  if (c == null || c.length == 0) { return false; }

  const code = c.charCodeAt(0);
  return (code >= 33 && code <= 47) ||
    (code >= 58 && code <= 64) ||
    (code >= 91 && code <= 96) ||
    (code >= 123 && code <= 126);
}

function markdownDelimiterInfo(text: string, pos: number): { marker: string, len: number, flags: number } | null {
  const marker = text[pos];
  if (marker != "*" && marker != "_") { return null; }
  if (marker == "_" && isAsciiAlnum(text[pos - 1]) && isAsciiAlnum(text[pos + 1])) {
    return null;
  }

  let runLen = 0;
  while (text[pos + runLen] == marker) {
    runLen += 1;
  }

  const len = runLen >= 3 ? 3 : runLen >= 2 ? 2 : 1;
  const flags = len == 3
    ? NoteInlineMarkFlags.Bold | NoteInlineMarkFlags.Italic
    : len == 2
      ? NoteInlineMarkFlags.Bold
      : NoteInlineMarkFlags.Italic;
  return { marker, len, flags };
}

function matchingInlineDelimiterIndex(stack: Array<InlineDelimiter>, marker: string, len: number): number {
  for (let i = stack.length - 1; i >= 0; --i) {
    if (stack[i].marker == marker && stack[i].len == len) {
      return i;
    }
  }
  return -1;
}

function chatGptMarkdownArtifactEnd(text: string, pos: number): number | null {
  if (text[pos] != CHATGPT_ARTIFACT_START) { return null; }

  const end = text.indexOf(CHATGPT_ARTIFACT_END, pos + 1);
  if (end < 0) { return null; }

  const body = text.substring(pos + 1, end);
  if (
    body.includes(CHATGPT_ARTIFACT_START) ||
    body.includes("\n") ||
    body.includes("\r") ||
    !body.includes(CHATGPT_ARTIFACT_SEPARATOR) ||
    !CHATGPT_ARTIFACT_BODY_RE.test(body)
  ) {
    return null;
  }

  return end + 1;
}

function normalizeMarkdownDocumentText(text: string): string {
  let result = "";
  for (let i = 0; i < text.length;) {
    const artifactEnd = chatGptMarkdownArtifactEnd(text, i);
    if (artifactEnd != null) {
      i = artifactEnd;
      continue;
    }

    const c = text[i];
    result += MARKDOWN_ASCII_EQUIVALENTS[c] ?? c;
    i += 1;
  }
  return result;
}

function outputInlineLength(output: Array<string>): number {
  return output.reduce((sum, part) => sum + part.length, 0);
}

function outputEndsInlineWhitespace(output: Array<string>): boolean {
  for (let i = output.length - 1; i >= 0; --i) {
    const part = output[i];
    if (part.length == 0) { continue; }
    const c = part[part.length - 1];
    return c == " " || c == "\t";
  }
  return false;
}

function trimTrailingInlineWhitespace(output: Array<string>, rawSpans: Array<RawInlineMarkSpan>): void {
  let changed = false;
  while (output.length > 0) {
    const part = output[output.length - 1];
    const trimmed = part.replace(/[ \t]+$/, "");
    if (trimmed.length == part.length) { break; }
    changed = true;
    if (trimmed.length == 0) {
      output.pop();
    } else {
      output[output.length - 1] = trimmed;
      break;
    }
  }

  if (!changed) { return; }
  const textLen = outputInlineLength(output);
  for (const span of rawSpans) {
    if (span.end > textLen) {
      span.end = Math.max(span.start, textLen);
    }
  }
}

function trimTrailingInlineUrls(rawUrls: Array<NoteUrl>, textLen: number): void {
  for (const url of rawUrls) {
    if (url.end > textLen) {
      url.end = Math.max(url.start, textLen);
    }
  }
}

function shouldTrimBeforeChatGptArtifactNextChar(c: string | undefined): boolean {
  return c == null || CHATGPT_ARTIFACT_TRIM_BEFORE.includes(c);
}

function skipMarkdownCodeSpan(text: string, pos: number): number {
  let tickLen = 0;
  while (text[pos + tickLen] == "`") {
    tickLen += 1;
  }

  const marker = "`".repeat(tickLen);
  const end = text.indexOf(marker, pos + tickLen);
  return end < 0 ? pos + 1 : end + tickLen;
}

function findMarkdownLinkLabelEnd(text: string, pos: number): number | null {
  if (text[pos] != "[") { return null; }
  let depth = 0;
  for (let i = pos; i < text.length; ++i) {
    const c = text[i];
    if (c == "\\" && i + 1 < text.length) {
      i += 1;
      continue;
    }
    if (c == "`") {
      i = skipMarkdownCodeSpan(text, i) - 1;
      continue;
    }
    if (c == "[") {
      depth += 1;
      continue;
    }
    if (c == "]") {
      depth -= 1;
      if (depth == 0) { return i; }
    }
  }
  return null;
}

function findMarkdownLinkDestinationEnd(text: string, pos: number): number | null {
  if (text[pos] != "(") { return null; }
  let depth = 0;
  for (let i = pos + 1; i < text.length; ++i) {
    const c = text[i];
    if (c == "\\" && i + 1 < text.length) {
      i += 1;
      continue;
    }
    if (c == "(") {
      depth += 1;
      continue;
    }
    if (c == ")") {
      if (depth == 0) { return i; }
      depth -= 1;
    }
  }
  return null;
}

function unescapeMarkdownLinkDestination(value: string): string {
  return value.replace(/\\([\\()[\]<>])/g, "$1");
}

function markdownLinkDestination(rawDestination: string): string | null {
  const trimmed = rawDestination.trim();
  if (trimmed == "") { return null; }

  const angleWrapped = /^<([^<>\r\n]*)>(?:\s+.*)?$/.exec(trimmed);
  if (angleWrapped != null) {
    const url = angleWrapped[1].trim();
    return url == "" ? null : unescapeMarkdownLinkDestination(url);
  }

  const token = /^[^\s]+/.exec(trimmed)?.[0] ?? "";
  const url = unescapeMarkdownLinkDestination(token).trim();
  return url == "" ? null : url;
}

function markdownLinkAt(text: string, pos: number): { label: string, url: string, end: number } | null {
  const labelEnd = findMarkdownLinkLabelEnd(text, pos);
  if (labelEnd == null || text[labelEnd + 1] != "(") { return null; }

  const destinationEnd = findMarkdownLinkDestinationEnd(text, labelEnd + 1);
  if (destinationEnd == null) { return null; }

  const url = markdownLinkDestination(text.substring(labelEnd + 2, destinationEnd));
  if (url == null) { return null; }

  return {
    label: text.substring(pos + 1, labelEnd),
    url,
    end: destinationEnd + 1,
  };
}

function markdownImageAt(text: string, pos: number): { altText: string, end: number } | null {
  if (text[pos] != "!" || text[pos + 1] != "[") { return null; }

  const labelEnd = findMarkdownLinkLabelEnd(text, pos + 1);
  if (labelEnd == null || text[labelEnd + 1] != "(") { return null; }

  const destinationEnd = findMarkdownLinkDestinationEnd(text, labelEnd + 1);
  if (destinationEnd == null) { return null; }

  if (markdownLinkDestination(text.substring(labelEnd + 2, destinationEnd)) == null) { return null; }

  return {
    altText: text.substring(pos + 2, labelEnd),
    end: destinationEnd + 1,
  };
}

function leadingEmptyAltMarkdownImageEnd(text: string): number | null {
  const image = markdownImageAt(text, 0);
  return image != null && image.altText == "" ? image.end : null;
}

function markdownAutolinkAt(text: string, pos: number): { title: string, url: string, end: number } | null {
  if (text[pos] != "<") { return null; }
  const end = text.indexOf(">", pos + 1);
  if (end < 0) { return null; }

  const value = text.substring(pos + 1, end);
  if (!/^https?:\/\/[^\s<>]+$/i.test(value)) { return null; }
  return { title: normalizeMarkdownDocumentText(value), url: value, end: end + 1 };
}

function countChars(text: string, char: string): number {
  let count = 0;
  for (let i = 0; i < text.length; ++i) {
    if (text[i] == char) { count += 1; }
  }
  return count;
}

function trimBareMarkdownUrlEnd(text: string, start: number, end: number): number {
  let trimmedEnd = end;
  while (trimmedEnd > start) {
    const c = text[trimmedEnd - 1];
    const candidate = text.substring(start, trimmedEnd);
    if (".,;:!?\"'".includes(c)) {
      trimmedEnd -= 1;
      continue;
    }
    if (c == ")" && countChars(candidate, ")") > countChars(candidate, "(")) {
      trimmedEnd -= 1;
      continue;
    }
    if (c == "]" && countChars(candidate, "]") > countChars(candidate, "[")) {
      trimmedEnd -= 1;
      continue;
    }
    if (c == "}" && countChars(candidate, "}") > countChars(candidate, "{")) {
      trimmedEnd -= 1;
      continue;
    }
    break;
  }
  return trimmedEnd;
}

function bareMarkdownUrlAt(text: string, pos: number): { title: string, url: string, end: number } | null {
  if (pos > 0 && /[A-Za-z0-9]/.test(text[pos - 1])) { return null; }

  const match = /^https?:\/\/[^\s<>]+/i.exec(text.substring(pos));
  if (match == null) { return null; }

  const end = trimBareMarkdownUrlEnd(text, pos, pos + match[0].length);
  const url = text.substring(pos, end);
  if (!/^https?:\/\/[^\s<>]+$/i.test(url)) { return null; }

  return { title: normalizeMarkdownDocumentText(url), url, end };
}

function flattenedInlineMarks(rawSpans: Array<RawInlineMarkSpan>, text: string): Array<NoteInlineMark> {
  if (rawSpans.length == 0 || text == "") { return []; }

  const boundaries = new Set<number>([0, text.length]);
  for (const span of rawSpans) {
    if (span.start < span.end) {
      boundaries.add(span.start);
      boundaries.add(span.end);
    }
  }

  const sortedBoundaries = Array.from(boundaries).sort((a, b) => a - b);
  const result: Array<NoteInlineMark> = [];
  for (let i = 0; i < sortedBoundaries.length - 1; ++i) {
    const start = sortedBoundaries[i];
    const end = sortedBoundaries[i + 1];
    if (start == end) { continue; }

    let flags = 0;
    for (const span of rawSpans) {
      if (span.start <= start && span.end >= end) {
        flags |= span.flags;
      }
    }
    if (flags != 0) {
      result.push({ start, end, flags });
    }
  }

  return normalizeNoteInlineMarks(result, text);
}

function normalizeTextDocumentLinkIconHints(
  hints: Array<TextDocumentLinkIconHint>,
  text: string,
): Array<TextDocumentLinkIconHint> {
  const textLen = text.length;
  const normalized = hints
    .map(hint => ({
      start: Math.trunc(hint.start),
      end: Math.trunc(hint.end),
    }))
    .filter(hint =>
      Number.isFinite(hint.start) &&
      Number.isFinite(hint.end) &&
      hint.start >= 0 &&
      hint.start < hint.end &&
      hint.end <= textLen)
    .sort((a, b) => a.start - b.start || a.end - b.end);

  const result: Array<TextDocumentLinkIconHint> = [];
  for (const hint of normalized) {
    const last = result[result.length - 1];
    if (last != null && last.start == hint.start && last.end == hint.end) { continue; }
    result.push(hint);
  }
  return result;
}

function copyMarkdownCodeSpan(text: string, pos: number, output: Array<string>): number {
  let tickLen = 0;
  while (text[pos + tickLen] == "`") {
    tickLen += 1;
  }

  const marker = "`".repeat(tickLen);
  const end = text.indexOf(marker, pos + tickLen);
  if (end < 0) {
    output.push(text[pos]);
    return pos + 1;
  }

  output.push(normalizeMarkdownDocumentText(text.substring(pos + tickLen, end)));
  return end + tickLen;
}

function parseMarkdownInline(text: string): TextDocumentInlineText {
  const output: Array<string> = [];
  const stack: Array<InlineDelimiter> = [];
  const rawSpans: Array<RawInlineMarkSpan> = [];
  const rawUrls: Array<NoteUrl> = [];
  const rawLinkIconHints: Array<TextDocumentLinkIconHint> = [];

  for (let i = 0; i < text.length;) {
    const c = text[i];

    if (c == "\\" && isMarkdownEscapableAsciiPunctuation(text[i + 1])) {
      output.push(text[i + 1]);
      i += 2;
      continue;
    }

    if (c == "`") {
      i = copyMarkdownCodeSpan(text, i, output);
      continue;
    }

    const artifactEnd = chatGptMarkdownArtifactEnd(text, i);
    if (artifactEnd != null) {
      const next = text[artifactEnd];
      const shouldSkipFollowingWhitespace = outputInlineLength(output) == 0 || outputEndsInlineWhitespace(output);
      if (shouldTrimBeforeChatGptArtifactNextChar(next)) {
        trimTrailingInlineWhitespace(output, rawSpans);
        trimTrailingInlineUrls(rawUrls, outputInlineLength(output));
      }
      i = artifactEnd;
      if (shouldSkipFollowingWhitespace) {
        while (text[i] == " " || text[i] == "\t") {
          i += 1;
        }
      }
      continue;
    }

    const link = c == "[" ? markdownLinkAt(text, i) : null;
    if (link != null) {
      const leadingImageEnd = leadingEmptyAltMarkdownImageEnd(link.label);
      const parsedLabel = parseMarkdownInline(leadingImageEnd == null ? link.label : link.label.substring(leadingImageEnd));
      const start = outputInlineLength(output);
      const end = start + parsedLabel.title.length;
      if (start < end) {
        output.push(parsedLabel.title);
        rawSpans.push(...parsedLabel.inlineMarks.map(mark => ({
          start: mark.start + start,
          end: mark.end + start,
          flags: mark.flags,
        })));
        rawLinkIconHints.push(...parsedLabel.linkIconHints.map(hint => ({
          start: hint.start + start,
          end: hint.end + start,
        })));
        if (leadingImageEnd != null) {
          rawLinkIconHints.push({ start, end });
        }
        rawUrls.push({ start, end, url: link.url });
      }
      i = link.end;
      continue;
    }

    const autolink = c == "<" ? markdownAutolinkAt(text, i) : null;
    if (autolink != null) {
      const start = outputInlineLength(output);
      const end = start + autolink.title.length;
      output.push(autolink.title);
      rawUrls.push({ start, end, url: autolink.url });
      i = autolink.end;
      continue;
    }

    const bareUrl = bareMarkdownUrlAt(text, i);
    if (bareUrl != null) {
      const start = outputInlineLength(output);
      const end = start + bareUrl.title.length;
      output.push(bareUrl.title);
      rawUrls.push({ start, end, url: bareUrl.url });
      i = bareUrl.end;
      continue;
    }

    const delimiter = markdownDelimiterInfo(text, i);
    if (delimiter != null) {
      const matchingIndex = matchingInlineDelimiterIndex(stack, delimiter.marker, delimiter.len);
      if (matchingIndex >= 0) {
        const opener = stack.splice(matchingIndex, 1)[0];
        const start = opener.outputStart;
        const end = output.join("").length;
        if (start < end) {
          rawSpans.push({ start, end, flags: opener.flags });
        }
      } else {
        stack.push({ ...delimiter, outputStart: output.join("").length });
      }
      i += delimiter.len;
      continue;
    }

    output.push(MARKDOWN_ASCII_EQUIVALENTS[c] ?? c);
    i += 1;
  }

  if (stack.length != 0) {
    return { title: normalizeMarkdownDocumentText(text), inlineMarks: [], urls: [], linkIconHints: [] };
  }

  const title = output.join("");
  return {
    title,
    inlineMarks: flattenedInlineMarks(rawSpans, title),
    urls: normalizeNoteUrls(rawUrls.filter(url => safeNoteLinkUrl(url.url) != null), title),
    linkIconHints: normalizeTextDocumentLinkIconHints(rawLinkIconHints, title),
  };
}

function splitMarkdownTableRow(line: string): Array<string> | null {
  let body = line.trim();
  if (body == "") { return null; }

  if (body.startsWith("|")) {
    body = body.substring(1);
  }
  if (body.endsWith("|") && (body.length < 2 || body[body.length - 2] != "\\")) {
    body = body.substring(0, body.length - 1);
  }

  const cells: Array<string> = [];
  let cell = "";
  let sawSeparator = false;
  for (let i = 0; i < body.length; ++i) {
    const c = body[i];
    if (c == "\\" && body[i + 1] == "|") {
      cell += "|";
      i += 1;
      continue;
    }
    if (c == "|") {
      cells.push(cell.trim());
      cell = "";
      sawSeparator = true;
      continue;
    }
    cell += c;
  }
  cells.push(cell.trim());

  if (!sawSeparator || cells.length < 2) { return null; }
  return cells;
}

function markdownTableSeparatorCellAlignment(cell: string): TextDocumentTableAlignment | null {
  const match = /^(:?)-+(:?)$/.exec(cell.trim());
  if (match == null) { return null; }
  const leading = match[1] != "";
  const trailing = match[2] != "";
  if (leading && trailing) { return "center"; }
  if (leading) { return "left"; }
  if (trailing) { return "right"; }
  return "unspecified";
}

function markdownTableSeparatorAlignments(cells: Array<string>): Array<TextDocumentTableAlignment> | null {
  if (cells.length < 2) { return null; }
  const alignments: Array<TextDocumentTableAlignment> = [];
  for (const cell of cells) {
    const alignment = markdownTableSeparatorCellAlignment(cell);
    if (alignment == null) { return null; }
    alignments.push(alignment);
  }
  return alignments;
}

function isMarkdownTableSeparatorRow(cells: Array<string>): boolean {
  return markdownTableSeparatorAlignments(cells) != null;
}

function plainInlineText(title: string): TextDocumentInlineText {
  return { title: normalizeMarkdownDocumentText(title), inlineMarks: [], urls: [], linkIconHints: [] };
}

function parseMarkdownTableAt(lines: Array<TextLine>, index: number): MarkdownTableParse | null {
  if (index + 1 >= lines.length) { return null; }

  const headerCells = splitMarkdownTableRow(lines[index].text);
  const separatorCells = splitMarkdownTableRow(lines[index + 1].text);
  if (headerCells == null || separatorCells == null) { return null; }
  const separatorAlignments = markdownTableSeparatorAlignments(separatorCells);
  if (separatorAlignments == null) { return null; }

  const columnCount = headerCells.length;
  const rows: Array<Array<string>> = [];
  let showSource = separatorCells.length < columnCount;
  for (let rowIndex = index + 2; rowIndex < lines.length; ++rowIndex) {
    const rowCells = splitMarkdownTableRow(lines[rowIndex].text);
    if (rowCells == null || isMarkdownTableSeparatorRow(rowCells)) { break; }
    while (rowCells.length > columnCount && rowCells[rowCells.length - 1] == "") { rowCells.pop(); }
    if (rowCells.length > columnCount) { showSource = true; }
    rows.push(rowCells);
  }

  const endIndex = index + 1 + rows.length;
  const start = lines[index].start;
  const end = lines[endIndex].end;
  // A short header can represent grouped columns. Widening it could put values
  // under the wrong labels, so show the original lines instead of dropping cells.
  if (showSource) {
    const source = lines.slice(index, endIndex + 1).map(line => line.text).join("\n");
    return {
      block: {
        kind: "paragraph",
        ...plainInlineText(source),
        headingLevel: null,
        noteFlags: NoteFlags.Code,
        start, end, ordinal: 0,
      },
      endIndex,
    };
  }

  return {
    block: {
      kind: "table",
      columns: headerCells.map(cell => parseMarkdownInline(cell).title),
      alignments: separatorAlignments.slice(0, columnCount),
      rows: rows.map((cells, ordinal) => {
        while (cells.length < columnCount) { cells.push(""); }
        const line = lines[index + 2 + ordinal];
        return { cells: cells.map(parseMarkdownInline), start: line.start, end: line.end, ordinal };
      }),
      start, end, ordinal: 0,
    },
    endIndex,
  };
}

function isMarkdownDividerLine(line: string): boolean {
  const trimmed = line.trim();
  return /^(-\s*){3,}$/.test(trimmed) ||
    /^(_\s*){3,}$/.test(trimmed) ||
    /^(\*\s*){3,}$/.test(trimmed);
}

function isMarkdownFrontMatterDelimiterLine(line: string, allowBom: boolean): boolean {
  const normalized = allowBom ? line.replace(/^\uFEFF/, "") : line;
  return normalized.trim() == "---";
}

function normalizeMarkdownFrontMatterScalar(value: string): string {
  const trimmed = value.trim();
  if (trimmed == "null" || trimmed == "~") { return ""; }

  if (trimmed.length >= 2 && trimmed[0] == "\"" && trimmed[trimmed.length - 1] == "\"") {
    const unescaped = trimmed.substring(1, trimmed.length - 1).replace(/\\(["\\/bfnrt])/g, (_, escaped: string) => {
      if (escaped == "b") { return "\b"; }
      if (escaped == "f") { return "\f"; }
      if (escaped == "n") { return "\n"; }
      if (escaped == "r") { return "\r"; }
      if (escaped == "t") { return "\t"; }
      return escaped;
    });
    return unescaped.replace(/[\r\n]+/g, " ");
  }

  if (trimmed.length >= 2 && trimmed[0] == "'" && trimmed[trimmed.length - 1] == "'") {
    return trimmed.substring(1, trimmed.length - 1).replace(/''/g, "'");
  }

  return trimmed;
}

function splitMarkdownFrontMatterInlineArray(value: string): Array<string> | null {
  const trimmed = value.trim();
  if (!trimmed.startsWith("[") || !trimmed.endsWith("]")) { return null; }

  const body = trimmed.substring(1, trimmed.length - 1).trim();
  if (body == "") { return []; }

  const parts: Array<string> = [];
  let part = "";
  let quote: string | null = null;
  for (let i = 0; i < body.length; ++i) {
    const c = body[i];
    if (quote != null) {
      part += c;
      if (c == "\\" && quote == "\"" && i + 1 < body.length) {
        i += 1;
        part += body[i];
        continue;
      }
      if (c == quote) {
        quote = null;
      }
      continue;
    }

    if (c == "\"" || c == "'") {
      quote = c;
      part += c;
      continue;
    }
    if (c == ",") {
      parts.push(normalizeMarkdownFrontMatterScalar(part));
      part = "";
      continue;
    }
    part += c;
  }
  parts.push(normalizeMarkdownFrontMatterScalar(part));

  return parts;
}

function markdownFrontMatterValueParts(value: string): Array<string> {
  const inlineArray = splitMarkdownFrontMatterInlineArray(value);
  if (inlineArray != null) { return inlineArray; }
  return [normalizeMarkdownFrontMatterScalar(value)];
}

function markdownFrontMatterRowValue(row: MarkdownFrontMatterRawRow): string {
  const separator = row.valueMode == "list" ? ", " : " ";
  return row.valueParts.filter(part => part.trim() != "").join(separator);
}

function appendMarkdownFrontMatterRowValue(row: MarkdownFrontMatterRawRow, value: string, line: TextLine, mode: "list" | "block"): void {
  row.valueParts.push(...markdownFrontMatterValueParts(value));
  if (row.valueMode != "block") {
    row.valueMode = mode;
  }
  row.end = line.end;
}

function parseMarkdownFrontMatterAt(lines: Array<TextLine>, index: number): MarkdownTableParse | null {
  if (index != 0 || lines.length < 3 || !isMarkdownFrontMatterDelimiterLine(lines[index].text, true)) {
    return null;
  }

  let endIndex = -1;
  for (let i = index + 1; i < lines.length; ++i) {
    if (isMarkdownFrontMatterDelimiterLine(lines[i].text, false)) {
      endIndex = i;
      break;
    }
  }
  if (endIndex < 0) { return null; }

  const rawRows: Array<MarkdownFrontMatterRawRow> = [];
  let currentRow: MarkdownFrontMatterRawRow | null = null;
  for (let i = index + 1; i < endIndex; ++i) {
    const line = lines[i];
    const trimmed = line.text.trim();
    if (trimmed == "" || trimmed.startsWith("#")) { continue; }

    if (line.text[0] != " " && line.text[0] != "\t") {
      const keyMatch = /^([^:\s][^:]*):(?:[ \t]*(.*))?$/.exec(line.text);
      if (keyMatch == null) { return null; }

      const key = normalizeMarkdownFrontMatterScalar(keyMatch[1]);
      if (key == "") { return null; }

      const value = keyMatch[2] ?? "";
      const isBlockScalar = /^[>|][-+]?$/.test(value.trim());
      currentRow = {
        key,
        valueParts: isBlockScalar ? [] : markdownFrontMatterValueParts(value),
        valueMode: isBlockScalar ? "block" : "scalar",
        start: line.start,
        end: line.end,
      };
      rawRows.push(currentRow);
      continue;
    }

    if (currentRow == null) { return null; }

    const listMatch = /^[ \t]+-[ \t]*(.*)$/.exec(line.text);
    if (listMatch != null) {
      appendMarkdownFrontMatterRowValue(currentRow, listMatch[1], line, "list");
      continue;
    }

    appendMarkdownFrontMatterRowValue(currentRow, trimmed, line, "block");
  }

  if (rawRows.length == 0) { return null; }

  const rows = rawRows.map((row, ordinal) => ({
    cells: [
      plainInlineText(row.key),
      parseMarkdownInline(markdownFrontMatterRowValue(row)),
    ],
    start: row.start,
    end: row.end,
    ordinal,
  }));

  return {
    block: {
      kind: "table",
      columns: ["key", "value"],
      alignments: ["unspecified", "unspecified"],
      rows,
      start: lines[index].start,
      end: lines[endIndex].end,
      ordinal: 0,
    },
    endIndex,
  };
}

function markdownCodeFenceInfo(line: string, listStack: Array<MarkdownListContainer>): MarkdownCodeFenceInfo | null {
  const leading = markdownLeadingWhitespaceInfo(line);
  const match = /^(`{3,})[^`]*$/.exec(line.substring(leading.index));
  if (match == null) { return null; }
  const listLevel = markdownListLevelContaining(leading.column, listStack);
  if (listLevel == null && leading.column > 3) { return null; }
  return { tickCount: match[1].length, column: leading.column, listLevel };
}

function isMarkdownCodeFenceClose(line: string, opening: MarkdownCodeFenceInfo): boolean {
  const leading = markdownLeadingWhitespaceInfo(line);
  const match = /^(`{3,})[ \t]*$/.exec(line.substring(leading.index));
  return match != null && match[1].length >= opening.tickCount && leading.column <= Math.max(3, opening.column + 3);
}

/** A line of a code block without the indent of its fence, or as much of that as it has. */
function markdownCodeLine(line: string, fenceColumn: number): string {
  let index = 0;
  let column = 0;
  while (index < line.length && column < fenceColumn && (line[index] == " " || line[index] == "\t")) {
    column = markdownColumnAfterChar(column, line[index]);
    index += 1;
  }
  return line.substring(index);
}

function parseMarkdownCodeBlockAt(
  lines: Array<TextLine>,
  index: number,
  listStack: Array<MarkdownListContainer>,
): MarkdownCodeBlockParse | null {
  const fence = markdownCodeFenceInfo(lines[index].text, listStack);
  if (fence == null) { return null; }

  const codeLines: Array<string> = [];
  let end = lines[index].end;
  let endIndex = index;
  for (let i = index + 1; i < lines.length; ++i) {
    end = lines[i].end;
    endIndex = i;
    if (isMarkdownCodeFenceClose(lines[i].text, fence)) {
      break;
    }
    codeLines.push(markdownCodeLine(lines[i].text, fence.column));
  }

  return {
    block: {
      kind: "paragraph",
      title: normalizeMarkdownDocumentText(codeLines.join("\n")),
      inlineMarks: [],
      urls: [],
      linkIconHints: [],
      headingLevel: null,
      noteFlags: noteFlagsWithIndentLevel(NoteFlags.Code, fence.listLevel == null ? 0 : fence.listLevel + 1),
      start: lines[index].start,
      end,
      ordinal: 0,
    },
    endIndex,
    listLevel: fence.listLevel,
  };
}

function markdownInlineForParagraphLines(lines: Array<TextLine>): TextDocumentInlineText {
  const titleParts: Array<string> = [];
  const inlineMarks: Array<NoteInlineMark> = [];
  const urls: Array<NoteUrl> = [];
  const linkIconHints: Array<TextDocumentLinkIconHint> = [];
  let offset = 0;

  for (const line of lines) {
    const trimmed = line.text.trim();
    if (trimmed == "") { continue; }
    const parsed = parseMarkdownInline(trimmed);
    if (titleParts.length > 0) {
      titleParts.push(" ");
      offset += 1;
    }
    titleParts.push(parsed.title);
    inlineMarks.push(...parsed.inlineMarks.map(mark => ({
      start: mark.start + offset,
      end: mark.end + offset,
      flags: mark.flags,
    })));
    urls.push(...parsed.urls.map(url => ({
      start: url.start + offset,
      end: url.end + offset,
      url: url.url,
    })));
    linkIconHints.push(...parsed.linkIconHints.map(hint => ({
      start: hint.start + offset,
      end: hint.end + offset,
    })));
    offset += parsed.title.length;
  }

  const title = titleParts.join("");
  return {
    title,
    inlineMarks: normalizeNoteInlineMarks(inlineMarks, title),
    urls: normalizeNoteUrls(urls, title),
    linkIconHints: normalizeTextDocumentLinkIconHints(linkIconHints, title),
  };
}

function appendMarkdownInlineTextBlock(block: TextDocumentTextBlock, parsed: TextDocumentInlineText): void {
  if (parsed.title == "") { return; }

  const separator = block.title == "" ? "" : " ";
  const offset = block.title.length + separator.length;
  block.title += `${separator}${parsed.title}`;
  block.inlineMarks = normalizeNoteInlineMarks([
    ...block.inlineMarks,
    ...parsed.inlineMarks.map(mark => ({
      start: mark.start + offset,
      end: mark.end + offset,
      flags: mark.flags,
    })),
  ], block.title);
  block.urls = normalizeNoteUrls([
    ...block.urls,
    ...parsed.urls.map(url => ({
      start: url.start + offset,
      end: url.end + offset,
      url: url.url,
    })),
  ], block.title);
  block.linkIconHints = normalizeTextDocumentLinkIconHints([
    ...block.linkIconHints,
    ...parsed.linkIconHints.map(hint => ({
      start: hint.start + offset,
      end: hint.end + offset,
    })),
  ], block.title);
}

/** The block a line of text inside the list item at listLevel joins, if any, rather than being a block of its own. */
function markdownListBlockToJoin(blocks: Array<TextDocumentBlock>, listLevel: number, afterBlankLine: boolean): TextDocumentTextBlock | null {
  const block = blocks[blocks.length - 1];
  if (block == null || block.kind != "paragraph") { return null; }
  if (noteHasListStyle(block.noteFlags)) {
    return noteIndentLevelFromFlags(block.noteFlags) == listLevel ? block : null;
  }
  return !afterBlankLine && block.noteFlags == noteFlagsWithIndentLevel(NoteFlags.None, listLevel + 1) ? block : null;
}

type TextDocumentBlockOptions = {
  /** Each non-blank line is its own paragraph, instead of consecutive lines joining into one. */
  linePerParagraph: boolean,
  /** A leading `---` block is front matter, made into a key/value table. */
  frontMatter: boolean,
};

const TEXT_FILE_BLOCK_OPTIONS: TextDocumentBlockOptions = { linePerParagraph: false, frontMatter: true };

/**
 * The blocks of markdown pasted into a note.
 *
 * Each line is its own paragraph. Joining consecutive lines, as markdown does, suits hard-wrapped prose, but pasted
 * text is more often a list of lines without markers (names, urls, items), and joining would make them one note. An
 * indented line under a list item still joins the item: the indent says it belongs there.
 *
 * Front matter is off: pasted text that starts with a `---` line is far more likely to be anything else than the start
 * of a markdown file, and reading it as front matter would turn the lines up to the next `---` into a table.
 */
export function parsePastedMarkdownBlocks(text: string): Array<TextDocumentBlock> {
  return parseTextDocumentBlocks(text, true, { linePerParagraph: true, frontMatter: false });
}

export function parseTextDocumentBlocks(
  text: string,
  parseMarkdown: boolean,
  options: TextDocumentBlockOptions = TEXT_FILE_BLOCK_OPTIONS,
): Array<TextDocumentBlock> {
  const lines = linesWithOffsets(text);
  const blocks: Array<TextDocumentBlock> = [];
  let paragraphLines: Array<TextLine> = [];
  let listStack: Array<MarkdownListContainer> = [];

  const flushParagraph = () => {
    if (paragraphLines.length == 0) { return; }
    const parsed = parseMarkdown
      ? markdownInlineForParagraphLines(paragraphLines)
      : {
        title: paragraphLines.map(line => line.text.trim()).filter(line => line != "").join(" "),
        inlineMarks: [],
        urls: [],
        linkIconHints: [],
      };
    if (parsed.title != "") {
      blocks.push({
        kind: "paragraph",
        title: parsed.title,
        inlineMarks: parsed.inlineMarks,
        urls: parsed.urls,
        linkIconHints: parsed.linkIconHints,
        headingLevel: null,
        noteFlags: NoteFlags.None,
        start: paragraphLines[0].start,
        end: paragraphLines[paragraphLines.length - 1].end,
        ordinal: blocks.length,
      });
    }
    paragraphLines = [];
  };

  for (let i = 0; i < lines.length; ++i) {
    const line = lines[i];

    const frontMatter = parseMarkdown && options.frontMatter ? parseMarkdownFrontMatterAt(lines, i) : null;
    if (frontMatter != null) {
      flushParagraph();
      listStack = [];
      frontMatter.block.ordinal = blocks.length;
      blocks.push(frontMatter.block);
      i = frontMatter.endIndex;
      continue;
    }

    if (line.text.trim() == "") {
      flushParagraph();
      continue;
    }

    const codeBlock = parseMarkdown ? parseMarkdownCodeBlockAt(lines, i, listStack) : null;
    if (codeBlock != null) {
      flushParagraph();
      listStack = codeBlock.listLevel == null ? [] : listStack.slice(0, codeBlock.listLevel + 1);
      codeBlock.block.ordinal = blocks.length;
      blocks.push(codeBlock.block);
      i = codeBlock.endIndex;
      continue;
    }

    const table = parseMarkdown ? parseMarkdownTableAt(lines, i) : null;
    if (table != null) {
      flushParagraph();
      listStack = [];
      table.block.ordinal = blocks.length;
      blocks.push(table.block);
      i = table.endIndex;
      continue;
    }

    if (parseMarkdown && isMarkdownDividerLine(line.text)) {
      flushParagraph();
      listStack = [];
      blocks.push({
        kind: "divider",
        start: line.start,
        end: line.end,
        ordinal: blocks.length,
      });
      continue;
    }

    const listMarker = parseMarkdown ? markdownListMarkerInfo(line.text, listStack) : null;
    if (listMarker != null) {
      flushParagraph();
      const parsed = parseMarkdownInline(listMarker.title);
      const listFlag = listMarker.kind == "bullet" ? NoteFlags.Bullet1 : NoteFlags.Numbered;
      blocks.push({
        kind: "paragraph",
        title: parsed.title,
        inlineMarks: parsed.inlineMarks,
        urls: parsed.urls,
        linkIconHints: parsed.linkIconHints,
        headingLevel: null,
        noteFlags: noteFlagsWithIndentLevel(listFlag, listMarker.indentLevel),
        start: line.start,
        end: line.end,
        ordinal: blocks.length,
      });
      listStack = listStack.slice(0, listMarker.indentLevel);
      listStack[listMarker.indentLevel] = { markerColumn: listMarker.markerColumn, bodyColumn: listMarker.bodyColumn };
      continue;
    }

    const listContinuation = parseMarkdown && paragraphLines.length == 0
      ? markdownListContinuationInfo(line.text, listStack)
      : null;
    if (listContinuation != null) {
      const parsed = parseMarkdownInline(listContinuation.title);
      const blockToJoin = markdownListBlockToJoin(blocks, listContinuation.indentLevel, lines[i - 1].text.trim() == "");
      if (blockToJoin != null) {
        appendMarkdownInlineTextBlock(blockToJoin, parsed);
        blockToJoin.end = line.end;
      } else {
        // Text after a code block or a child list. Its level keeps the list going: see assignFlowListItemNumbers.
        blocks.push({
          kind: "paragraph",
          title: parsed.title,
          inlineMarks: parsed.inlineMarks,
          urls: parsed.urls,
          linkIconHints: parsed.linkIconHints,
          headingLevel: null,
          noteFlags: noteFlagsWithIndentLevel(NoteFlags.None, listContinuation.indentLevel + 1),
          start: line.start,
          end: line.end,
          ordinal: blocks.length,
        });
      }
      listStack = listStack.slice(0, listContinuation.indentLevel + 1);
      continue;
    }

    const heading = headingInfo(line.text);
    if (heading != null) {
      flushParagraph();
      listStack = [];
      const parsed = parseMarkdown
        ? parseMarkdownInline(heading.title)
        : { title: heading.title, inlineMarks: [], urls: [], linkIconHints: [] };
      blocks.push({
        kind: "heading",
        title: parsed.title,
        inlineMarks: parsed.inlineMarks,
        urls: parsed.urls,
        linkIconHints: parsed.linkIconHints,
        headingLevel: heading.level,
        noteFlags: noteFlagsForHeadingLevel(heading.level),
        start: line.start,
        end: line.end,
        ordinal: blocks.length,
      });
      continue;
    }

    listStack = [];
    paragraphLines.push(line);
    if (options.linePerParagraph) { flushParagraph(); }
  }
  flushParagraph();

  return blocks;
}
