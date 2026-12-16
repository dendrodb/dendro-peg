//! Port of DuckDB v2.0.1 `Parser::NormalizeSQLString` / `StripUnicodeSpaces`
//! (`src/parser/parser.cpp`), including UTF-8 validation (`utf8proc` behavior
//! reproduced with a local UTF-8 validator) and byte-offset preservation.

use crate::types::ParseError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Utf8Status {
    Ascii,
    NonAscii,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Utf8Validation {
    pub status: Utf8Status,
    pub invalid_pos: usize,
    pub byte_mismatch: bool,
}

/// Port of the UTF-8 validation performed by `Parser::NormalizeSQLString`.
pub fn validate_utf8(bytes: &[u8]) -> Utf8Validation {
    let n = bytes.len();
    let mut i = 0usize;
    let mut non_ascii = false;
    while i < n {
        let c = bytes[i];
        if c < 0x80 {
            i += 1;
            continue;
        }
        non_ascii = true;
        let start = i;
        let (need, mut codepoint) = if (c & 0xE0) == 0xC0 {
            let cp = (c & 0x1F) as u32;
            if cp < 2 {
                return Utf8Validation {
                    status: Utf8Status::Invalid,
                    invalid_pos: start,
                    byte_mismatch: false,
                };
            }
            (1usize, cp)
        } else if (c & 0xF0) == 0xE0 {
            (2usize, (c & 0x0F) as u32)
        } else if (c & 0xF8) == 0xF0 {
            (3usize, (c & 0x07) as u32)
        } else {
            return Utf8Validation {
                status: Utf8Status::Invalid,
                invalid_pos: start,
                byte_mismatch: true,
            };
        };
        if i + need >= n {
            return Utf8Validation {
                status: Utf8Status::Invalid,
                invalid_pos: start,
                byte_mismatch: true,
            };
        }
        for k in 1..=need {
            let cc = bytes[i + k];
            if (cc & 0xC0) != 0x80 {
                return Utf8Validation {
                    status: Utf8Status::Invalid,
                    invalid_pos: i + k,
                    byte_mismatch: true,
                };
            }
            codepoint = (codepoint << 6) | ((cc & 0x3F) as u32);
        }
        const MIN_CP: [u32; 4] = [0, 0x80, 0x800, 0x10000];
        if codepoint < MIN_CP[need] {
            return Utf8Validation {
                status: Utf8Status::Invalid,
                invalid_pos: start,
                byte_mismatch: false,
            };
        }
        if (0xD800..=0xDFFF).contains(&codepoint) {
            return Utf8Validation {
                status: Utf8Status::Invalid,
                invalid_pos: start,
                byte_mismatch: false,
            };
        }
        if codepoint > 0x10FFFF {
            return Utf8Validation {
                status: Utf8Status::Invalid,
                invalid_pos: start,
                byte_mismatch: false,
            };
        }
        i += need + 1;
    }
    Utf8Validation {
        status: if non_ascii {
            Utf8Status::NonAscii
        } else {
            Utf8Status::Ascii
        },
        invalid_pos: 0,
        byte_mismatch: false,
    }
}

fn is_valid_dollar_tag_first(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn is_valid_dollar_tag_subsequent(c: u8) -> bool {
    is_valid_dollar_tag_first(c) || c.is_ascii_digit()
}

#[derive(Clone, Copy, Debug)]
struct UnicodeSpace {
    pos: usize,
    bytes: usize,
}

fn replace_unicode_spaces(
    query: &[u8],
    unicode_spaces: &[UnicodeSpace],
) -> Option<Vec<u8>> {
    if unicode_spaces.is_empty() {
        return None;
    }
    let mut new_query = Vec::with_capacity(query.len());
    let mut prev = 0usize;
    for usp in unicode_spaces {
        new_query.extend_from_slice(&query[prev..usp.pos]);
        for _ in 0..usp.bytes {
            new_query.push(b' ');
        }
        prev = usp.pos + usp.bytes;
    }
    new_query.extend_from_slice(&query[prev..]);
    Some(new_query)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Regular,
    InQuotes,
    InDollarQuotes,
    InComment,
    End,
}

/// Port of `StripUnicodeSpaces` (query bytes are already UTF-8 valid).
fn strip_unicode_spaces(query: &[u8]) -> Option<Vec<u8>> {
    const NBSP_LEN: usize = 2;
    const USP_LEN: usize = 3;
    let qsize = query.len();
    let mut pos = 0usize;
    let mut quote = 0u8;
    let mut dollar_quote_tag: Vec<u8> = Vec::new();
    let mut unicode_spaces: Vec<UnicodeSpace> = Vec::new();
    let mut flow = Flow::Regular;

    loop {
        match flow {
            Flow::Regular => {
                let mut jumped = false;
                while pos + 2 < qsize {
                    let c0 = query[pos];
                    if c0 == 0xC2 {
                        if query[pos + 1] == 0xA0 {
                            unicode_spaces.push(UnicodeSpace {
                                pos,
                                bytes: NBSP_LEN,
                            });
                        }
                    }
                    if c0 == 0xE2 {
                        if query[pos + 1] == 0x80 {
                            if query[pos + 2] >= 0x80 && query[pos + 2] <= 0x8B {
                                unicode_spaces.push(UnicodeSpace {
                                    pos,
                                    bytes: USP_LEN,
                                });
                            } else if query[pos + 2] == 0xAF {
                                unicode_spaces.push(UnicodeSpace {
                                    pos,
                                    bytes: USP_LEN,
                                });
                            }
                        } else if query[pos + 1] == 0x81 {
                            if query[pos + 2] == 0x9F {
                                unicode_spaces.push(UnicodeSpace {
                                    pos,
                                    bytes: USP_LEN,
                                });
                            } else if query[pos + 2] == 0xA0 {
                                unicode_spaces.push(UnicodeSpace {
                                    pos,
                                    bytes: USP_LEN,
                                });
                            }
                        }
                    } else if c0 == 0xE3 {
                        if query[pos + 1] == 0x80 && query[pos + 2] == 0x80 {
                            unicode_spaces.push(UnicodeSpace {
                                pos,
                                bytes: USP_LEN,
                            });
                        }
                    } else if c0 == 0xEF {
                        if query[pos + 1] == 0xBB && query[pos + 2] == 0xBF {
                            unicode_spaces.push(UnicodeSpace {
                                pos,
                                bytes: USP_LEN,
                            });
                        }
                    } else if c0 == b'"' || c0 == b'\'' {
                        quote = c0;
                        pos += 1;
                        flow = Flow::InQuotes;
                        jumped = true;
                        break;
                    } else if c0 == b'$'
                        && (query[pos + 1] == b'$' || is_valid_dollar_tag_first(query[pos + 1]))
                    {
                        pos += 1;
                        let start = pos;
                        let mut inner_jumped = false;
                        while pos + 2 < qsize {
                            if query[pos] == b'$' {
                                dollar_quote_tag = query[start..pos].to_vec();
                                flow = Flow::InDollarQuotes;
                                inner_jumped = true;
                                break;
                            }
                            if !is_valid_dollar_tag_subsequent(query[pos]) {
                                flow = Flow::Regular;
                                inner_jumped = true;
                                break;
                            }
                            pos += 1;
                        }
                        if inner_jumped {
                            jumped = true;
                            break;
                        }
                        flow = Flow::End;
                        jumped = true;
                        break;
                    } else if c0 == b'-' && query[pos + 1] == b'-' {
                        flow = Flow::InComment;
                        jumped = true;
                        break;
                    }
                    pos += 1;
                }
                if jumped {
                    continue;
                }
                flow = Flow::End;
            }
            Flow::InQuotes => {
                let mut jumped = false;
                while pos + 1 < qsize {
                    if query[pos] == quote {
                        if query[pos + 1] == quote {
                            pos += 1;
                        } else {
                            pos += 1;
                            flow = Flow::Regular;
                            jumped = true;
                            break;
                        }
                    }
                    pos += 1;
                }
                if jumped {
                    continue;
                }
                flow = Flow::End;
            }
            Flow::InDollarQuotes => {
                let mut jumped = false;
                while pos + 2 < qsize {
                    if query[pos] == b'$'
                        && qsize - (pos + 1) >= dollar_quote_tag.len() + 1
                        && query[pos + dollar_quote_tag.len() + 1] == b'$'
                        && query[pos + 1..pos + 1 + dollar_quote_tag.len()]
                            == dollar_quote_tag[..]
                    {
                        pos += dollar_quote_tag.len() + 1;
                        flow = Flow::Regular;
                        jumped = true;
                        break;
                    }
                    pos += 1;
                }
                if jumped {
                    continue;
                }
                flow = Flow::End;
            }
            Flow::InComment => {
                let mut jumped = false;
                while pos < qsize {
                    if query[pos] == b'\n' || query[pos] == b'\r' {
                        flow = Flow::Regular;
                        jumped = true;
                        break;
                    }
                    pos += 1;
                }
                if jumped {
                    continue;
                }
                flow = Flow::End;
            }
            Flow::End => break,
        }
    }
    replace_unicode_spaces(query, &unicode_spaces)
}

/// Normalizes raw query bytes exactly like `Parser::NormalizeSQLString`.
pub fn normalize_sql_bytes(sql: &[u8]) -> Result<Vec<u8>, ParseError> {
    let result = validate_utf8(sql);
    if result.status == Utf8Status::Invalid {
        let reason = if result.byte_mismatch {
            "byte sequence mismatch"
        } else {
            "invalid unicode"
        };
        return Err(ParseError::new(
            format!("Invalid UTF-8 in query ({})", reason),
            result.invalid_pos,
            true,
        ));
    }
    if result.status == Utf8Status::Ascii {
        return Ok(sql.to_vec());
    }
    match strip_unicode_spaces(sql) {
        Some(normalized) => Ok(normalized),
        None => Ok(sql.to_vec()),
    }
}

/// Normalizes a SQL string exactly like `Parser::NormalizeSQLString`.
pub fn normalize_sql(sql: &str) -> Result<String, ParseError> {
    let bytes = normalize_sql_bytes(sql.as_bytes())?;
    String::from_utf8(bytes).map_err(|e| {
        ParseError::new(
            "Invalid UTF-8 in query (invalid unicode)",
            e.utf8_error().valid_up_to(),
            true,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_is_unchanged() {
        assert_eq!(normalize_sql("SELECT 1").unwrap(), "SELECT 1");
        assert_eq!(validate_utf8(b"abc").status, Utf8Status::Ascii);
    }

    #[test]
    fn utf8_validation_matches_utf8proc_categories() {
        assert_eq!(validate_utf8("é".as_bytes()).status, Utf8Status::NonAscii);
        assert_eq!(validate_utf8("😀".as_bytes()).status, Utf8Status::NonAscii);
        // overlong 0xC0 0x80
        let v = validate_utf8(&[0xC0, 0x80]);
        assert_eq!(v.status, Utf8Status::Invalid);
        assert_eq!(v.invalid_pos, 0);
        assert!(!v.byte_mismatch);
        // truncated sequence
        let v = validate_utf8(&[0xE2, 0x82]);
        assert_eq!(v.status, Utf8Status::Invalid);
        assert_eq!(v.invalid_pos, 0);
        assert!(v.byte_mismatch);
        // bad continuation byte
        let v = validate_utf8(&[0xE2, 0x28, 0xA1]);
        assert_eq!(v.status, Utf8Status::Invalid);
        assert_eq!(v.invalid_pos, 1);
        assert!(v.byte_mismatch);
        // surrogate U+D800 = ED A0 80
        let v = validate_utf8(&[0xED, 0xA0, 0x80]);
        assert_eq!(v.status, Utf8Status::Invalid);
        assert!(!v.byte_mismatch);
        // invalid lead byte
        let v = validate_utf8(&[0xFF]);
        assert_eq!(v.status, Utf8Status::Invalid);
        assert!(v.byte_mismatch);
    }

    #[test]
    fn invalid_utf8_reports_offset() {
        let err = normalize_sql_bytes(b"SELECT \xFF").unwrap_err();
        assert!(err.message.contains("byte sequence mismatch"));
        assert_eq!(err.offset, 7);
        assert!(err.syntax_error);
    }

    #[test]
    fn strips_unicode_spaces_preserving_byte_offsets() {
        // NBSP between SELECT and 1, em space between 1 and +.
        let sql = "SELECT\u{00A0}1\u{2003}+ 2";
        let normalized = normalize_sql(sql).unwrap();
        assert_eq!(normalized.len(), sql.len());
        assert_eq!(normalized, "SELECT  1   + 2");
    }

    #[test]
    fn does_not_strip_unicode_spaces_in_strings_identifiers_or_comments() {
        let sql = "SELECT '\u{00A0}', \"\u{2003}\", 1 -- \u{00A0}\n";
        let normalized = normalize_sql(sql).unwrap();
        assert_eq!(normalized, sql);
        // Upstream StripUnicodeSpaces only skips quoted strings and `--`
        // comments, not block comments; NBSP is replaced by two spaces.
        let sql = "SELECT 1 /* \u{00A0} */";
        assert_eq!(normalize_sql(sql).unwrap(), "SELECT 1 /*    */");
        let sql = "SELECT $tag$\u{00A0}$tag$";
        assert_eq!(normalize_sql(sql).unwrap(), sql);
    }

    #[test]
    fn strips_unicode_space_outside_quotes_after_dollar_quote() {
        let sql = "SELECT $tag$a$tag$\u{00A0},\u{2003}2";
        let normalized = normalize_sql(sql).unwrap();
        // Upstream exits in_dollar_quotes at the closing '$' and advances the
        // main loop from there; the following NBSP is scanned as part of a
        // failed dollar-tag start and is left untouched, while the em space
        // becomes three spaces (byte-length preserving).
        assert_eq!(normalized, "SELECT $tag$a$tag$\u{00A0},   2");
    }

    #[test]
    fn bom_is_treated_as_unicode_space() {
        assert_eq!(
            normalize_sql("\u{FEFF}SELECT 1").unwrap(),
            "   SELECT 1"
        );
    }
}
