use crate::depth::{document_too_deep, MAX_DOCUMENT_DEPTH};
use crate::error::ParseError;
use crate::lexer::{Segment, Token, TokenKind};
use crate::value::{ScalarType, ScalarValue};

#[derive(Debug, Clone)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum AstNode {
    Object {
        fields: Vec<AstField>,
        pos: Pos,
    },
    Array {
        items: Vec<AstNode>,
        pos: Pos,
    },
    Scalar {
        value: ScalarValue,
        pos: Pos,
        /// True when this scalar was synthesized by the parser as whitespace
        /// between concatenated tokens (not user-authored).
        separator: bool,
    },
    Concat {
        nodes: Vec<AstNode>,
        pos: Pos,
    },
    /// A `${...}` or `${?...}` substitution node.
    ///
    /// `#[non_exhaustive]` on the variant means callers that pattern-match
    /// must use `..` for any fields they do not bind — ensures that adding
    /// new fields (e.g. `list_suffix`) does not silently break downstream
    /// exhaustive matches.
    #[non_exhaustive]
    Substitution {
        segments: Vec<Segment>,
        optional: bool,
        /// True when the substitution carries a `[]` suffix for env-var-list
        /// expansion (`${X[]}` / `${?X[]}`).
        list_suffix: bool,
        pos: Pos,
    },
    Include {
        path: String,
        required: bool,
        is_file: bool,
        /// How many levels hold the included keys, from the root of the
        /// outermost document: what the included file counts on from.
        level: usize,
        pos: Pos,
    },
    /// `include package("identifier", "file")` — E11 package-include qualifier.
    ///
    /// Only produced when the `include-package` feature is enabled; the variant
    /// exists behind `#[cfg(feature = "include-package")]` so downstream
    /// exhaustive matches are unaffected on the default feature set.
    #[cfg(feature = "include-package")]
    #[non_exhaustive]
    PackageInclude {
        identifier: String,
        file: String,
        required: bool,
        /// As in [`Include`](AstNode::Include).
        level: usize,
        pos: Pos,
    },
}

#[derive(Debug, Clone)]
pub struct AstField {
    pub key: Vec<String>,
    pub value: AstNode,
    pub append: bool,
    pub pos: Pos,
}

/// Entry point: parse a slice of tokens into an AST.
pub fn parse_tokens(tokens: &[Token]) -> Result<AstNode, ParseError> {
    parse_included(tokens, 1)
}

/// Parse an included document whose root's keys go into an object `level`
/// levels deep (1: the root of the outermost document), so that the nesting
/// limit holds for the document the includes make together.
pub(crate) fn parse_included(tokens: &[Token], level: usize) -> Result<AstNode, ParseError> {
    let mut parser = Parser {
        tokens,
        pos: 0,
        // The root object enters one level, the one its keys go into.
        depth: level - 1,
    };
    parser.skip(&[TokenKind::Newline]);
    if parser.peek_kind() == TokenKind::LBrace {
        let first_pos = parser.current_pos();
        parser.pos += 1;
        let node = parser.parse_object(true)?;
        let mut all_fields = match node {
            AstNode::Object { fields, .. } => fields,
            _ => unreachable!(),
        };

        // Loop: merge additional braced objects or trailing unbraced fields
        loop {
            parser.skip(&[TokenKind::Newline]);
            if parser.peek_kind() == TokenKind::Eof {
                break;
            }
            if parser.peek_kind() == TokenKind::LBrace {
                parser.pos += 1;
                let extra = parser.parse_object(true)?;
                if let AstNode::Object { fields, .. } = extra {
                    all_fields.extend(fields);
                }
            } else {
                // Remaining tokens are unbraced root fields
                let extra = parser.parse_object(false)?;
                if let AstNode::Object { fields, .. } = extra {
                    all_fields.extend(fields);
                }
                break; // unbraced parse consumes to EOF
            }
        }

        // Verify no remaining tokens after braced root (e.g. stray `}`)
        parser.skip(&[TokenKind::Newline]);
        if parser.peek_kind() != TokenKind::Eof {
            let pos = parser.current_pos();
            return Err(ParseError {
                message: format!(
                    "unexpected token after closing brace: {:?}",
                    parser.peek_kind()
                ),
                line: pos.line,
                col: pos.col,
            });
        }

        Ok(AstNode::Object {
            fields: all_fields,
            pos: first_pos,
        })
    } else if parser.peek_kind() == TokenKind::LBracket {
        // S3.5 (HOCON.md L989-991): "both JSON and HOCON allow arrays as root
        // values in a document" — an array-root document is valid syntax. The
        // object-rooted Config API rejects it AFTER the parse, at the Config
        // boundary (src/lib.rs) or include-load site (include_loader.rs),
        // matching Lightbend's Parseable.forceParsedToObject (WrongType, not
        // a syntax error). Malformed arrays and trailing content remain
        // syntax errors. The node is anchored at the opening `[` so the type
        // error can point at the bracket.
        let bracket_pos = parser.current_pos();
        parser.pos += 1;
        let arr = parser.parse_array()?;
        parser.skip(&[TokenKind::Newline]);
        if parser.peek_kind() != TokenKind::Eof {
            let pos = parser.current_pos();
            return Err(ParseError {
                message: format!(
                    "unexpected token after root array: {:?}",
                    parser.peek_kind()
                ),
                line: pos.line,
                col: pos.col,
            });
        }
        match arr {
            AstNode::Array { items, .. } => Ok(AstNode::Array {
                items,
                pos: bracket_pos,
            }),
            _ => unreachable!("parse_array returns AstNode::Array"),
        }
    } else {
        // S3.4: an unbraced root ends at EOF. parse_object(false) also stops
        // at a `}`, which has no open brace to match here; without this check
        // everything after it was silently dropped (rs.hocon#211). Lightbend:
        // "unbalanced close brace '}' with no open brace". The loop leaves
        // only at Eof or RBrace, so anything left here is that `}`.
        let root = parser.parse_object(false)?;
        parser.skip(&[TokenKind::Newline]);
        if parser.peek_kind() != TokenKind::Eof {
            debug_assert_eq!(parser.peek_kind(), TokenKind::RBrace);
            let pos = parser.current_pos();
            return Err(ParseError {
                message: "unbalanced close brace '}' with no open brace".to_string(),
                line: pos.line,
                col: pos.col,
            });
        }
        Ok(root)
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    /// Current object/array nesting. Checked on the way in rather than
    /// recovered from afterwards: in Rust a stack overflow is an abort, so
    /// there is nothing to recover from (see crate::depth).
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek_kind(&self) -> TokenKind {
        self.tokens
            .get(self.pos)
            .map_or(TokenKind::Eof, |t| t.kind.clone())
    }

    /// Whether the next token is a quoted or triple-quoted string.
    fn peek_is_quoted(&self) -> bool {
        self.tokens.get(self.pos).is_some_and(|t| t.is_quoted)
    }

    fn peek_value(&self) -> &str {
        self.tokens.get(self.pos).map_or("", |t| t.value.as_str())
    }

    fn peek_line(&self) -> usize {
        self.tokens.get(self.pos).map_or(0, |t| t.line)
    }

    fn peek_col(&self) -> usize {
        self.tokens.get(self.pos).map_or(0, |t| t.col)
    }

    fn peek_preceding_space(&self) -> bool {
        self.tokens.get(self.pos).is_some_and(|t| t.preceding_space)
    }

    /// Returns the literal preceding-whitespace string of the current peek token,
    /// or `""` if no token / no whitespace. Used by `parse_key` for E13 path-WS
    /// preservation (xx.hocon#42).
    fn peek_preceding_whitespace(&self) -> &str {
        self.tokens
            .get(self.pos)
            .map_or("", |t| t.preceding_whitespace.as_str())
    }

    fn current_pos(&self) -> Pos {
        Pos {
            line: self.peek_line(),
            col: self.peek_col(),
        }
    }

    fn advance_get(&mut self) -> (TokenKind, String, usize, usize) {
        if let Some(t) = self.tokens.get(self.pos) {
            let result = (t.kind.clone(), t.value.clone(), t.line, t.col);
            self.pos += 1;
            result
        } else {
            (TokenKind::Eof, String::new(), 0, 0)
        }
    }

    fn advance(&mut self) {
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
    }

    /// Enter one level of nesting, or refuse.
    ///
    /// The error names the limit rather than the position, because a document
    /// this deep has no single interesting position — every level looks the
    /// same, and the fix is structural.
    fn enter(&mut self) -> Result<(), ParseError> {
        self.enter_levels(1, self.current_pos())
    }

    /// Takes on `levels` levels at once, for a construct at `pos`.
    fn enter_levels(&mut self, levels: usize, pos: Pos) -> Result<(), ParseError> {
        // Checked before the increment so the counter is never left above the
        // limit for an error path to unwind through.
        if self.depth + levels > MAX_DOCUMENT_DEPTH {
            return Err(ParseError {
                message: document_too_deep(),
                line: pos.line,
                col: pos.col,
            });
        }
        self.depth += levels;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn skip(&mut self, kinds: &[TokenKind]) {
        while kinds.contains(&self.peek_kind()) {
            self.advance();
        }
    }

    fn parse_object(&mut self, expect_closing_brace: bool) -> Result<AstNode, ParseError> {
        self.enter()?;
        let out = self.parse_object_inner(expect_closing_brace);
        self.leave();
        out
    }

    fn parse_object_inner(&mut self, expect_closing_brace: bool) -> Result<AstNode, ParseError> {
        let p = self.current_pos();
        let mut fields: Vec<AstField> = Vec::new();

        loop {
            self.skip(&[TokenKind::Newline]);
            let kind = self.peek_kind();
            if kind == TokenKind::Eof || kind == TokenKind::RBrace {
                break;
            }

            // include directive
            if kind == TokenKind::Unquoted && self.peek_value() == "include" {
                self.advance();
                fields.push(self.parse_include()?);
                self.skip(&[TokenKind::Newline]);
                if self.peek_kind() == TokenKind::Comma {
                    self.advance();
                }
                self.skip(&[TokenKind::Newline]);
                continue;
            }

            // S12.5 (HOCON.md L570): record whether the first key token is quoted
            // so we can enforce the `include` reservation below.
            let first_key_is_quoted = self.peek_is_quoted();

            // key
            let key_pos = self.current_pos();
            let key = self.parse_key()?;

            // S12.5: `include` is reserved as the first *unquoted* path element in a key.
            // The bare form (`include = 1`, `include += [1]`, `include { ... }`) is already
            // rejected via parse_include() above (L191 branch). The dotted form
            // (`include.foo = 1`) falls through here because the lexer emits
            // `include.foo` as a single Unquoted token that does not equal the bare
            // 7-char string "include".
            if !first_key_is_quoted {
                if let Some(first) = key.first() {
                    if first == "include" {
                        return Err(ParseError {
                            message: "'include' is reserved at the start of a key path \
                                      expression; use \"include\" (quoted) or rename the \
                                      key (HOCON.md L570)"
                                .to_string(),
                            line: key_pos.line,
                            col: key_pos.col,
                        });
                    }
                }
            }

            // value separator (optional)
            self.skip(&[TokenKind::Newline]);
            let mut append = false;
            let sep_kind = self.peek_kind();
            match sep_kind {
                TokenKind::Equals => {
                    self.advance();
                }
                TokenKind::PlusEquals => {
                    // E8 step 4: a key that is all number-lex characters,
                    // written right against `+=` (`1+= 2`), has its `+`
                    // swallowed by the greedy number run (`1+`), which is not
                    // a number — an error in Lightbend. `1 += 2` is fine. A
                    // digit or `-` starts number-lex, whether or not a number
                    // follows (`-+= 2`, `-e+= 2`).
                    if self.peek_preceding_whitespace().is_empty() {
                        if let Some(prev) = self.pos.checked_sub(1).and_then(|i| self.tokens.get(i))
                        {
                            if prev.kind == TokenKind::Unquoted
                                && prev
                                    .value
                                    .starts_with(|c: char| c == '-' || c.is_ascii_digit())
                                && prev
                                    .value
                                    .chars()
                                    .all(|c| matches!(c, '0'..='9' | '.' | 'e' | 'E' | '+' | '-'))
                            {
                                return Err(ParseError {
                                    message: format!(
                                        "reserved character '+' in \"{}+\" (write `{} += …` with a space)",
                                        prev.value, prev.value
                                    ),
                                    line: self.peek_line(),
                                    col: self.peek_col(),
                                });
                            }
                        }
                    }
                    self.advance();
                    append = true;
                }
                TokenKind::Colon => {
                    self.advance();
                }
                TokenKind::LBrace => { /* key { ... } shorthand — no advance */ }
                TokenKind::Newline | TokenKind::Eof => {}
                _ => {
                    let line = self.peek_line();
                    let col = self.peek_col();
                    return Err(ParseError {
                        message: format!("unexpected token after key: {:?}", sep_kind),
                        line,
                        col,
                    });
                }
            }

            self.skip(&[TokenKind::Newline]);
            // `a.b.c = v` is `a { b { c = v } }`: each segment after the first
            // is a level of the tree, and counts like a written one. So does
            // the array that `+=` puts the value in.
            let key_levels = key.len().saturating_sub(1) + usize::from(append);
            self.enter_levels(key_levels, key_pos.clone())?;
            let value = self.parse_value();
            self.depth -= key_levels;
            let value = value?;
            fields.push(AstField {
                key,
                value,
                append,
                pos: key_pos,
            });

            // trailing separator
            self.skip(&[TokenKind::Newline]);
            if self.peek_kind() == TokenKind::Comma {
                self.advance();
            }
            self.skip(&[TokenKind::Newline]);
        }

        if expect_closing_brace {
            if self.peek_kind() != TokenKind::RBrace {
                let line = self.peek_line();
                let col = self.peek_col();
                return Err(ParseError {
                    message: "expected }".into(),
                    line,
                    col,
                });
            }
            self.advance();
        }

        Ok(AstNode::Object { fields, pos: p })
    }

    fn parse_key(&mut self) -> Result<Vec<String>, ParseError> {
        let mut segments: Vec<String> = Vec::new();
        let mut trailing_dot = false;
        // Position of the '.' that set trailing_dot. Used by the post-loop
        // BadPath error so the diagnostic points at the offending dot itself,
        // not the unrelated next token (`=` / `{` / EOF) that exposed the
        // empty-trailing-segment. Set in both the unquoted ends-with-'.' branch
        // and the standalone-dot branch.
        let mut trailing_dot_line: usize = 0;
        let mut trailing_dot_col: usize = 0;
        // S10.8 (HOCON.md L317 + L553-560): "path expressions work like value
        // concatenations" — when the next key token has whitespace before it
        // (and is not a dot-continuation), it is a space-concat continuation
        // that merges into the LAST existing segment, using the LITERAL
        // whitespace from the source (preceding_whitespace, not a hardcoded ' '):
        //   `a b = 1`         → ['a b']
        //   `a b c : 42`      → ['a b c']        (spec L556 example)
        //   `a.b c = 1`       → ['a', 'b c']     (concat into last segment)
        //   `"a" b = 1`       → ['a b']          (quoted + unquoted)
        // E13 (xx.hocon#42) — path-expression whitespace is preserved verbatim
        // around dots, including the tab variant pw07:
        //   `a b. c = 1`      → ['a b', ' c']    (leading ' ' on " c" preserved)
        //   `a b.\tc = 1`     → ['a b', '\tc']   (HOCON_WS tab uniformly preserved)
        //   `a .b = 1`        → ['a ', 'b']      (trailing ' ' on 'a', leading
        //                                          dot still separator)
        //   `a . b = 1`       → ['a ', ' b']     (both sides preserved)
        //   `a. .b = 1`       → ['a', ' ', 'b']  (dot-WS-dot: WS becomes its
        //                                          own segment between two dots)
        // Newlines break the chain (S10.7): the lexer emits a Newline token
        // which falls through to the loop's else branch and exits.
        //
        // S8.6 (HOCON.md L270-276) is NOT enforced on key path segments per E13
        // (xx.hocon#42): the rule is value-position lexer-disambiguation, not a
        // key-parser rule. Lightbend accepts `foo -bar = 1`, `foo.-bar = 1`, etc.
        let mut space_concat = false;
        // Captured WS from a trailing-dot continuation: the next post-dot
        // segment's first piece gets this WS prepended (E13 path-WS rule).
        let mut post_dot_prefix = String::new();

        loop {
            let kind = self.peek_kind();
            if self.peek_is_quoted() {
                let val = self.peek_value().to_string();
                let ws = self.peek_preceding_whitespace().to_string();
                self.advance();
                if space_concat && !segments.is_empty() {
                    // E13: preceding WS verbatim, then quoted content merged into last segment.
                    let last_idx = segments.len() - 1;
                    segments[last_idx].push_str(&ws);
                    segments[last_idx].push_str(&val);
                } else if !post_dot_prefix.is_empty() {
                    // post-dot WS becomes leading prefix on the new quoted segment
                    let prefix = std::mem::take(&mut post_dot_prefix);
                    segments.push(format!("{}{}", prefix, val));
                } else {
                    segments.push(val); // quoted: no dot split
                }
                trailing_dot = false;
            } else if kind == TokenKind::Unquoted {
                let val = self.peek_value().to_string();
                let ws = self.peek_preceding_whitespace().to_string();
                // Capture position BEFORE advance so we can point at the
                // trailing dot (if any) inside this token in the post-loop
                // BadPath error.
                let val_line = self.peek_line();
                let val_col = self.peek_col();
                self.advance();
                // S11.7 (HOCON.md L515-519): an empty path element must always
                // be written as a quoted `""`. `a..b` / `.a` / `a...c` are
                // invalid and must error — the same rule parse_subst_body
                // already enforces for `${...}` paths ("empty segment in path",
                // lexer.rs), which cannot be shared verbatim here because that
                // check runs over a char stream while key paths arrive as
                // already-lexed tokens with the dots embedded in the text.
                //
                // Two empty pieces are legitimate and are skipped:
                //  - a LEADING empty piece when segments already exist — the dot
                //    is a separator continuing the path, not a new element
                //    (`"b.c".d` lexes as `.d`; E13's `a .b` / `a. .b` likewise);
                //  - a TRAILING empty piece, left to the `trailing_dot`
                //    machinery below, which lets a continuation token supply the
                //    next element (`a."".b`) and otherwise errors after the loop.
                let pieces: Vec<&str> = val.split('.').collect();
                for (i, piece) in pieces.iter().enumerate() {
                    if !piece.is_empty() {
                        continue;
                    }
                    let leading = i == 0;
                    let trailing = i == pieces.len() - 1;
                    if (leading && !segments.is_empty()) || (trailing && !leading) {
                        continue;
                    }
                    // Point at the offending dot: for a leading empty piece that
                    // is the token's first char; for an interior one it is the
                    // second of the adjacent pair, i.e. past the preceding
                    // pieces and the `i` dots separating them.
                    let dot_offset =
                        pieces[..i].iter().map(|p| p.chars().count()).sum::<usize>() + i;
                    return Err(ParseError {
                        message: format!(
                            "path has {} — empty key segment not allowed \
                             (use a quoted \"\" for an empty element; HOCON.md path rules)",
                            if leading {
                                "a leading period '.'"
                            } else {
                                "two adjacent periods '.'"
                            }
                        ),
                        line: val_line,
                        col: val_col + dot_offset,
                    });
                }
                // S8.1: `+` is reserved in keys too, except as the exponent
                // sign of a key that is a number literal (`1e+5 = 1`, as in
                // Lightbend); `a+b = 1` and `a.1e+5 = 1` are errors.
                if let Some(offset) = reserved_plus_offset(&val) {
                    return Err(ParseError {
                        message: reserved_plus(&val),
                        line: val_line,
                        col: val_col + offset,
                    });
                }
                // Split unquoted key at dots. Only the legitimate leading /
                // trailing empties survive the check above, and both are
                // handled by the branch logic below rather than as segments.
                let new_segments: Vec<String> = pieces
                    .iter()
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .collect();
                if space_concat && !segments.is_empty() {
                    // E13 path-WS preservation: the literal preceding WS becomes
                    // trailing on the PREVIOUS segment, uniformly. Then:
                    //  - if raw starts with '.', the dot is a separator (S11.1)
                    //    and filtered pieces (if any) become new segments;
                    //  - otherwise the first piece merges into the just-extended
                    //    segment, with remaining pieces as new segments.
                    let last_idx = segments.len() - 1;
                    segments[last_idx].push_str(&ws);
                    if val.starts_with('.') {
                        segments.extend(new_segments);
                    } else if !new_segments.is_empty() {
                        let mut iter = new_segments.into_iter();
                        let head = iter.next().expect("checked !is_empty above");
                        segments[last_idx].push_str(&head);
                        segments.extend(iter);
                    }
                } else if !post_dot_prefix.is_empty() && val.starts_with('.') {
                    // E13 dot-WS-dot case (e.g. `a. .b = 1`): after a trailing
                    // dot from the previous token, the WS-then-dot sequence
                    // means the WS becomes its OWN path segment (between the
                    // two dot separators), and the leading dot starts a new
                    // segment chain. Lightbend: `a. .b = 1` →
                    // {"a":{" ":{"b":1}}} = ['a', ' ', 'b']. Empirically
                    // verified via typesafe-config 1.4.3 probe.
                    let prefix = std::mem::take(&mut post_dot_prefix);
                    segments.push(prefix);
                    segments.extend(new_segments);
                } else if !post_dot_prefix.is_empty() && !new_segments.is_empty() {
                    // post-dot WS becomes leading prefix on the new segment (E13)
                    let prefix = std::mem::take(&mut post_dot_prefix);
                    let mut iter = new_segments.into_iter();
                    let head = iter.next().expect("checked !is_empty above");
                    segments.push(format!("{}{}", prefix, head));
                    segments.extend(iter);
                } else {
                    segments.extend(new_segments);
                }
                trailing_dot = val.ends_with('.');
                if trailing_dot {
                    // Char-count offset (unquoted keys are single-line, so col
                    // arithmetic is safe; chars().count() is used instead of
                    // len() to keep non-ASCII keys correct).
                    let dot_offset = val.chars().count().saturating_sub(1);
                    trailing_dot_line = val_line;
                    trailing_dot_col = val_col + dot_offset;
                }
            } else {
                if segments.is_empty() {
                    let line = self.peek_line();
                    let col = self.peek_col();
                    return Err(ParseError {
                        message: format!("expected key, got {:?}", kind),
                        line,
                        col,
                    });
                }
                break;
            }
            // The continuation we just took has been consumed.
            space_concat = false;

            if trailing_dot {
                // E13: if the next token has preceding whitespace, capture it
                // as the post-dot prefix to be applied in the next iteration.
                if (self.peek_kind() == TokenKind::Unquoted || self.peek_is_quoted())
                    && !self.peek_preceding_whitespace().is_empty()
                {
                    post_dot_prefix = self.peek_preceding_whitespace().to_string();
                } else {
                    post_dot_prefix.clear();
                }
                continue;
            }

            // Check for explicit dot separator between segments (e.g. "a"."b" or "a".b).
            // A standalone "." token or an unquoted token starting with "." (e.g. ".d" from
            // `"b.c".d`) both indicate a path separator; in the latter case the token is
            // re-read in the next iteration and the leading dot is consumed via split('.').
            if self.peek_kind() == TokenKind::Unquoted
                && self.peek_value().starts_with('.')
                && !self.peek_preceding_space()
            {
                if self.peek_value() == "." {
                    // Capture the dot's own position BEFORE advance so the
                    // post-loop BadPath error reports the offending dot, not
                    // the unrelated next token.
                    trailing_dot_line = self.peek_line();
                    trailing_dot_col = self.peek_col();
                    self.advance(); // consume the standalone dot separator
                                    // Mark trailing_dot=true so the post-loop guard fires if
                                    // the next token is not a continuation (e.g. `"a". = 1`).
                                    // Caught by Codex + Claude multi-agent-review convergence
                                    // on the initial PR: pre-fix, `"a". = 1` silently parsed
                                    // as `{"a":1}` while Lightbend rejects with BadPath.
                    trailing_dot = true;
                    // After consuming the separator, check WS on the token AFTER
                    // it for post-dot prefix preservation (E13).
                    if (self.peek_kind() == TokenKind::Unquoted || self.peek_is_quoted())
                        && !self.peek_preceding_whitespace().is_empty()
                    {
                        post_dot_prefix = self.peek_preceding_whitespace().to_string();
                    } else {
                        // Symmetric with the paired branch at the trailing-dot
                        // continuation above — clear any stale prefix so it
                        // cannot leak into a later iteration's segment.
                        post_dot_prefix.clear();
                    }
                }
                // For ".d"-style tokens, fall through to the next loop iteration
                // which will split ".d" on '.' → ["", "d"] and push "d".
                continue;
            }

            // S10.8 space-concat continuation: an unquoted-or-quoted token
            // separated from the previous key token by whitespace is part of
            // the same key.
            if (self.peek_kind() == TokenKind::Unquoted || self.peek_is_quoted())
                && self.peek_preceding_space()
            {
                space_concat = true;
                continue;
            }

            break;
        }

        // E13 pw06: a key path ending with `.` (e.g. `a b. = 1`) creates an
        // empty trailing segment. Lightbend throws BadPath; we match —
        // loosening S8.6-in-key and preserving path-WS does NOT cascade into
        // accepting empty path segments.
        if trailing_dot {
            return Err(ParseError {
                message: "path has a trailing period '.' — empty key segment not allowed (HOCON.md path rules)".into(),
                line: trailing_dot_line,
                col: trailing_dot_col,
            });
        }

        Ok(segments)
    }

    /// Parses an include up to its end: it has one `(` and one `)` per
    /// `required`, `file` and `package`, and a newline, `,`, `}` or the end of
    /// the document follows (o3co/xx.hocon#129).
    fn parse_include(&mut self) -> Result<AstField, ParseError> {
        let start = self.pos;
        let (field, wrappers) = self.parse_include_argument()?;
        let opening: String = self.tokens[start..self.pos]
            .iter()
            .filter(|t| t.kind == TokenKind::Unquoted)
            .flat_map(|t| t.value.chars().filter(|c| matches!(c, '(' | ')')))
            .collect();
        if opening != "(".repeat(wrappers) {
            return Err(ParseError {
                message: "expected one '(' after each include qualifier".into(),
                line: field.pos.line,
                col: field.pos.col,
            });
        }

        // `))` lexes as one token, `) )` as two; `)x` closes nothing.
        let mut open = wrappers;
        while self.peek_kind() == TokenKind::Unquoted && self.peek_value().chars().all(|c| c == ')')
        {
            let closed = self.peek_value().len();
            if closed > open {
                return Err(ParseError {
                    message: "unexpected ')' after the include".into(),
                    line: self.peek_line(),
                    col: self.peek_col() + open,
                });
            }
            open -= closed;
            self.advance();
        }
        let expected = match self.peek_kind() {
            _ if open > 0 => "')' to close the include",
            TokenKind::Newline | TokenKind::Comma | TokenKind::RBrace | TokenKind::Eof => {
                return Ok(field)
            }
            _ => "a newline or ',' after the include",
        };
        Err(ParseError {
            message: format!("expected {expected}, got {:?}", self.peek_kind()),
            line: self.peek_line(),
            col: self.peek_col(),
        })
    }

    /// Parses an include up to its last quoted string, and returns how many of
    /// `required`, `file` and `package` it has.
    fn parse_include_argument(&mut self) -> Result<(AstField, usize), ParseError> {
        let p = self.current_pos();
        self.skip(&[TokenKind::Newline]);

        // Determine whether `required(...)` is present.
        //
        // The lexer produces unquoted tokens by consuming everything that is not
        // a stop character.  Parentheses are NOT stop characters, so the lexer
        // can produce tokens like:
        //   "required("          — from `required(`
        //   "required(file("     — from `required(file(`
        //   "required"           — from `required` (space before `(`)
        //   "required(package("  — from `required(package(`  [E11]
        //
        // We normalise all of these into: required=true, cursor pointing at the
        // inner content after the `(` of `required(`.
        let kind = self.peek_kind();
        let raw = if kind == TokenKind::Unquoted {
            self.peek_value().to_string()
        } else {
            String::new()
        };

        let required = raw == "required" || raw.starts_with("required(");

        // Tracks whether `file(` has already been consumed as part of the
        // `required(file(` mega-token.
        let mut file_prefix_consumed = false;
        // Tracks whether `package(` has already been consumed (E11).
        let mut package_prefix_consumed = false;

        if required {
            if raw == "required" {
                // Separate tokens: consume "required", then expect "(" (possibly fused with "file(" or "package(")
                self.advance();
                if self.peek_kind() == TokenKind::Unquoted && self.peek_value().starts_with('(') {
                    let val = self.peek_value().to_string();
                    if val == "(" {
                        self.advance(); // standalone "(" — inner content is next token
                    } else {
                        // Token is "(file(...)" or "(package(..." or similar — strip leading "("
                        let after_paren = &val[1..]; // strip leading "("
                        if after_paren == "file("
                            || after_paren.starts_with("file(")
                            || after_paren == "file"
                        {
                            file_prefix_consumed = true;
                            self.advance(); // consume "(file(..." token; path follows
                        } else if after_paren == "package(" || after_paren.starts_with("package(") {
                            package_prefix_consumed = true;
                            self.advance();
                        }
                        // else: bare "(content" — inner content; fall through to path reading below
                    }
                } else {
                    return Err(ParseError {
                        message: "expected '(' after 'required' in an include".into(),
                        line: self.peek_line(),
                        col: self.peek_col(),
                    });
                }
            } else {
                // raw starts with "required(" — consume this token.
                // Check if `file(` or `package(` is also embedded.
                let after_req = &raw["required(".len()..];
                if after_req == "file(" || after_req.starts_with("file(") {
                    file_prefix_consumed = true;
                }
                // Also handle "required(file" (split at space — unlikely but safe)
                if after_req == "file" {
                    file_prefix_consumed = true; // next token will be "("
                }
                // E11: "required(package(" fused token
                if after_req == "package(" || after_req.starts_with("package(") {
                    package_prefix_consumed = true;
                }
                self.advance(); // consume "required(..." token
            }
        }

        // ── E11: package("identifier", "file") qualifier ─────────────────────
        #[cfg(feature = "include-package")]
        {
            // Detect "package(" in current token (without required) OR already consumed.
            //
            // The lexer fuses `package(` into one Unquoted token when there is no space.
            // When the user writes `include package ("id", "file")` (space before `(`),
            // the lexer emits `package` as a standalone Unquoted token — handle that form
            // for consistency with how `file(...)` accepts the spaced `file (...)` form.
            let is_package_fused = self.peek_kind() == TokenKind::Unquoted
                && (self.peek_value() == "package(" || self.peek_value().starts_with("package("));
            let is_package_spaced = !package_prefix_consumed
                && self.peek_kind() == TokenKind::Unquoted
                && self.peek_value() == "package";
            let is_package = package_prefix_consumed || is_package_fused || is_package_spaced;

            if is_package {
                let err_line = self.peek_line();
                let err_col = self.peek_col();

                if !package_prefix_consumed {
                    // Consume "package" or "package(" token
                    self.advance();
                    // Spaced form: "package" was consumed as a standalone token.
                    // The next token must be "(" (possibly fused with other chars, but
                    // for the spaced case the lexer emits a bare "(" Unquoted token).
                    if is_package_spaced {
                        if self.peek_kind() == TokenKind::Unquoted
                            && self.peek_value().starts_with('(')
                        {
                            self.advance(); // consume the "(" token
                        } else {
                            return Err(ParseError {
                                message: "include package: expected '(' after 'package'".into(),
                                line: err_line,
                                col: err_col,
                            });
                        }
                    }
                }

                // Expect first quoted string: identifier
                if !self.peek_is_quoted() {
                    return Err(ParseError {
                        message: format!(
                            "include package(): expected quoted identifier as first argument, got {:?}",
                            self.peek_kind()
                        ),
                        line: err_line,
                        col: err_col,
                    });
                }
                let identifier = self.peek_value().to_string();
                self.advance();

                // E11 decision 1: identifier must be non-empty
                if identifier.is_empty() {
                    return Err(ParseError {
                        message: "include package(): identifier must be non-empty".into(),
                        line: err_line,
                        col: err_col,
                    });
                }

                // Expect comma separator
                if self.peek_kind() != TokenKind::Comma {
                    // One-arg form — reject per E11 decision 2
                    return Err(ParseError {
                        message: "include package() requires two arguments (identifier, file); \
                                  one-arg form is not supported (E11 decision 2)"
                            .into(),
                        line: err_line,
                        col: err_col,
                    });
                }
                self.advance(); // consume comma

                // Expect second quoted string: file
                if !self.peek_is_quoted() {
                    return Err(ParseError {
                        message: format!(
                            "include package(): expected quoted file as second argument, got {:?}",
                            self.peek_kind()
                        ),
                        line: err_line,
                        col: err_col,
                    });
                }
                let file_arg = self.peek_value().to_string();
                self.advance();

                // E11 decision 6: validate file argument (on the unescaped string value
                // already produced by the lexer — lexer unescapes quoted strings).
                validate_package_file_arg(&file_arg, err_line, err_col)?;

                let field = AstField {
                    key: vec![],
                    value: AstNode::PackageInclude {
                        identifier,
                        file: file_arg,
                        required,
                        level: self.depth,
                        pos: p.clone(),
                    },
                    append: false,
                    pos: p,
                };
                return Ok((field, usize::from(required) + 1));
            }
        }

        // ── Non-E11: detect package() form and reject it when feature is disabled ──
        // When include-package feature is OFF, `include package(...)` and
        // `include required(package(...))` must error with a clear message rather than
        // silently falling through to standard include parsing.
        #[cfg(not(feature = "include-package"))]
        {
            let is_package_token = self.peek_kind() == TokenKind::Unquoted
                && (self.peek_value() == "package("
                    || self.peek_value().starts_with("package(")
                    || self.peek_value() == "package"); // spaced form: `include package (...)`
                                                        // package_prefix_consumed can be true when required(package(... was tokenized
                                                        // as a fused token; the normalization above sets it regardless of feature flag.
            if is_package_token || package_prefix_consumed {
                return Err(ParseError {
                    message: "include package(...) requires the 'include-package' feature".into(),
                    line: self.peek_line(),
                    col: self.peek_col(),
                });
            }
        }

        // ── Standard include forms: bare / file() ────────────────────────────

        let path;
        let mut is_file = file_prefix_consumed;
        if self.peek_is_quoted() {
            // Simple: include required("path") or include "path"
            path = self.peek_value().to_string();
            self.advance();
        } else if (self.peek_kind() == TokenKind::Unquoted
            && (self.peek_value() == "file" || self.peek_value().starts_with("file(")))
            || file_prefix_consumed
        {
            // file("path") form — possibly with required( already consumed.
            is_file = true;
            let err_line = self.peek_line();
            let err_col = self.peek_col();

            if !file_prefix_consumed {
                // Consume the "file(" (or "file") token
                self.advance();
            }

            // Skip any remaining unquoted junk between file( and the quoted path
            while !self.peek_is_quoted() && self.peek_kind() != TokenKind::Eof {
                self.advance();
            }
            if self.peek_kind() == TokenKind::Eof {
                return Err(ParseError {
                    message: "expected include path".into(),
                    line: err_line,
                    col: err_col,
                });
            }
            path = self.peek_value().to_string();
            self.advance();
        } else {
            let line = self.peek_line();
            let col = self.peek_col();
            return Err(ParseError {
                message: format!("expected include path, got {:?}", self.peek_kind()),
                line,
                col,
            });
        }

        let field = AstField {
            key: vec![],
            value: AstNode::Include {
                path,
                required,
                is_file,
                level: self.depth,
                pos: p.clone(),
            },
            append: false,
            pos: p,
        };
        let wrappers = usize::from(required) + usize::from(is_file);
        Ok((field, wrappers))
    }

    // No helper methods for package validation in parser — it's a module-level fn.

    fn parse_value(&mut self) -> Result<AstNode, ParseError> {
        let p = self.current_pos();
        let mut parts: Vec<AstNode> = Vec::new();

        loop {
            let kind = self.peek_kind();
            match kind {
                TokenKind::Eof
                | TokenKind::Newline
                | TokenKind::RBrace
                | TokenKind::RBracket
                | TokenKind::Comma => break,
                _ => {}
            }

            let had_space = self.peek_preceding_space() && !parts.is_empty();
            // S10.5: inner whitespace between simple values is preserved verbatim,
            // so capture the literal run (not a collapsed single space) before the
            // node match advances past the token.
            let preceding_ws = if had_space {
                self.peek_preceding_whitespace().to_string()
            } else {
                String::new()
            };
            let t_line = self.peek_line();
            let t_col = self.peek_col();

            let node = match kind {
                TokenKind::LBrace => {
                    self.advance();
                    self.parse_object(true)?
                }
                TokenKind::LBracket => {
                    self.advance();
                    self.parse_array()?
                }
                TokenKind::Substitution => {
                    let (optional, segs, list_suffix) = self
                        .tokens
                        .get(self.pos)
                        .and_then(|t| t.subst.as_ref())
                        .map(|p| (p.optional, p.segments.clone(), p.list_suffix))
                        .unwrap_or((false, Vec::new(), false));
                    let (_, _value, line, col) = self.advance_get();
                    AstNode::Substitution {
                        segments: segs,
                        optional,
                        list_suffix,
                        pos: Pos { line, col },
                    }
                }
                TokenKind::QuotedString | TokenKind::TripleQuotedString => {
                    let (_, val, line, col) = self.advance_get();
                    AstNode::Scalar {
                        value: ScalarValue::string(val),
                        pos: Pos { line, col },
                        separator: false,
                    }
                }
                TokenKind::Unquoted => {
                    let (_, val, line, col) = self.advance_get();
                    AstNode::Scalar {
                        value: parse_scalar_value(&val).map_err(|(message, offset)| {
                            ParseError {
                                message,
                                line,
                                col: col + offset,
                            }
                        })?,
                        pos: Pos { line, col },
                        separator: false,
                    }
                }
                // S8.1: outside quotes `:` and `=` never belong to a value.
                TokenKind::Colon | TokenKind::Equals if !parts.is_empty() => {
                    let (_, val, line, col) = self.advance_get();
                    return Err(ParseError {
                        message: format!(
                            "reserved character '{val}' after a value (quote it to use it as text)"
                        ),
                        line,
                        col,
                    });
                }
                _ => break,
            };

            if had_space {
                // Preserve the literal whitespace run (S10.5). Defensive fallback to
                // a single space if the lexer reported preceding_space but captured no
                // chars (should not happen for value-position whitespace, which is
                // pure HOCON_WS with no comments).
                let sep = if preceding_ws.is_empty() {
                    " ".to_string()
                } else {
                    preceding_ws
                };
                parts.push(AstNode::Scalar {
                    value: ScalarValue::string(sep),
                    pos: Pos {
                        line: t_line,
                        col: t_col,
                    },
                    separator: true,
                });
            }
            parts.push(node);
        }

        if parts.is_empty() {
            let line = self.peek_line();
            let col = self.peek_col();
            return Err(ParseError {
                message: "expected value".into(),
                line,
                col,
            });
        }

        if parts.len() == 1 {
            return Ok(parts.into_iter().next().unwrap());
        }

        Ok(AstNode::Concat {
            nodes: parts,
            pos: p,
        })
    }

    fn parse_array(&mut self) -> Result<AstNode, ParseError> {
        self.enter()?;
        let out = self.parse_array_inner();
        self.leave();
        out
    }

    fn parse_array_inner(&mut self) -> Result<AstNode, ParseError> {
        let p = self.current_pos();
        let mut items: Vec<AstNode> = Vec::new();

        loop {
            self.skip(&[TokenKind::Newline]);
            if self.peek_kind() == TokenKind::RBracket || self.peek_kind() == TokenKind::Eof {
                break;
            }
            items.push(self.parse_value()?);
            self.skip(&[TokenKind::Newline]);
            if self.peek_kind() == TokenKind::Comma {
                self.advance();
            }
            self.skip(&[TokenKind::Newline]);
        }

        if self.peek_kind() != TokenKind::RBracket {
            let line = self.peek_line();
            let col = self.peek_col();
            return Err(ParseError {
                message: "expected ]".into(),
                line,
                col,
            });
        }
        self.advance();

        Ok(AstNode::Array { items, pos: p })
    }
}

/// Validate the `file` argument of `include package("id", "file")` per E11 decision 6.
///
/// Validation runs on the HOCON-unescaped string (the value the lexer returns for
/// `TokenKind::QuotedString`, which is already unescaped). This means `"x\\y.conf"`
/// in source becomes `x\y.conf` (one backslash) at the parser level — and that
/// single backslash is what the validator checks.
///
/// Rules (E11 decision 6):
/// - non-empty string
/// - forward-slash separators only (backslash `\` rejected)
/// - no leading `/` (absolute paths rejected)
/// - no `.` or `..` segments (path traversal rejected)
/// - no consecutive `/` (e.g., `a//b.conf` rejected)
#[cfg(feature = "include-package")]
fn validate_package_file_arg(file: &str, line: usize, col: usize) -> Result<(), ParseError> {
    if file.is_empty() {
        return Err(ParseError {
            message: "include package(): file argument must be non-empty (E11 decision 6)".into(),
            line,
            col,
        });
    }
    if file.contains('\\') {
        return Err(ParseError {
            message: "include package(): file argument must use forward-slash separators only; \
                      backslash is not allowed (E11 decision 6)"
                .into(),
            line,
            col,
        });
    }
    if file.starts_with('/') {
        return Err(ParseError {
            message:
                "include package(): file argument must not be an absolute path (E11 decision 6)"
                    .into(),
            line,
            col,
        });
    }
    for segment in file.split('/') {
        if segment.is_empty() {
            return Err(ParseError {
                message: "include package(): file argument must not contain consecutive slashes \
                          (E11 decision 6)"
                    .into(),
                line,
                col,
            });
        }
        if segment == "." || segment == ".." {
            return Err(ParseError {
                message: format!(
                    "include package(): file argument must not contain '.' or '..' segments; \
                     got {:?} (E11 decision 6)",
                    segment
                ),
                line,
                col,
            });
        }
    }
    Ok(())
}

/// Whether `raw` begins a JSON-number-shaped literal, which number-lex
/// attempts (E8): a digit, `-` then a digit, or `-.` then a digit. This
/// excludes Rust-only float literals like `-inf`/`-nan` that `f64::parse`
/// would accept but Lightbend's `parseDouble` rejects, and `.5` / `-foo`,
/// which stay unquoted text. A `-.` run is number-lexed but never converts
/// (see `may_convert`).
fn starts_like_number(raw: &str) -> bool {
    matches!(
        raw.as_bytes(),
        [b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..] | [b'-', b'.', b'0'..=b'9', ..]
    )
}

/// Whether a number-lexed run may convert at all (E8 step 3). Since Lightbend
/// 1.4.10 (lightbend/config#861) a run that starts with `-.` fails to
/// convert, like a `.` run: `-.5` is text, and by the `+` rule `-.5e+3` is an
/// error (xx.hocon#140).
fn may_convert(run: &str) -> bool {
    !run.starts_with("-.")
}

/// Whether a number-lexed run converts to a number (E8 step 3): it may
/// convert, and it parses as a Java long or double.
fn run_is_number(run: &str) -> bool {
    may_convert(run) && (run.parse::<i64>().is_ok() || run.parse::<f64>().is_ok())
}

/// Error for a `+` outside quotes that is not a number's exponent sign.
fn reserved_plus(raw: &str) -> String {
    format!("reserved character '+' in \"{raw}\" (quote it to use it as text)")
}

/// The char offset of the first `+` in `raw` that is not the exponent sign
/// of a leading number literal, if any. A `+` is fine only when `raw` starts
/// like a number and the `+` lies in its greedy `[0-9.eE+-]` run, which
/// parses as a number.
fn reserved_plus_offset(raw: &str) -> Option<usize> {
    let first_plus = |text: &str| text.find('+').map(|i| text[..i].chars().count());
    if !starts_like_number(raw) {
        return first_plus(raw);
    }
    let run_end = raw
        .find(|c: char| !matches!(c, '0'..='9' | '.' | 'e' | 'E' | '+' | '-'))
        .unwrap_or(raw.len());
    let run = &raw[..run_end];
    if !run_is_number(run) {
        return first_plus(run).or_else(|| first_plus(&raw[run_end..]).map(|i| i + run_end));
    }
    first_plus(&raw[run_end..]).map(|i| i + run[..].chars().count())
}

/// Classify an unquoted value token. An error carries its message and the
/// char offset within `raw` it points at.
fn parse_scalar_value(raw: &str) -> Result<ScalarValue, (String, usize)> {
    match raw {
        "true" | "false" => {
            return Ok(ScalarValue::new(raw.to_string(), ScalarType::Boolean));
        }
        "null" => return Ok(ScalarValue::null()),
        _ => {}
    }

    // S8.1 + E8 step 4 (us15): outside quotes `+` is a reserved character,
    // accepted only as the exponent sign of a number literal (`1e+5`).
    // Number-lex greedily consumes `[0-9.eE+-]` (Lightbend
    // `Tokenizer.pullNumber`); a `+` is fine only inside such a run that
    // parses as a number. Text may follow the number (`1e+5ms` is the number
    // `1e+5` concatenated with `ms`, a string), but a `+` anywhere else is an
    // error: `1e+x`, `1+2`, `1.2.3+build`, `abc+1`, `a+b`.
    if let Some(offset) = reserved_plus_offset(raw) {
        return Err((reserved_plus(raw), offset));
    }

    // Number detection per E8 (xx.hocon#31): greedy Java numeric semantics,
    // for runs that start like a JSON number (see `starts_like_number`), less
    // the `-.` runs that do not convert (step 3, see `may_convert`).
    if starts_like_number(raw) && may_convert(raw) {
        // S10.11 (go.hocon#133): a numeric value stringifies "as written in the
        // source file" when it is the target of a substitution inside a string
        // concatenation. Lightbend keeps the original lexeme ("05" → "26.05")
        // for stringification while still rendering the standalone value
        // semantically (getInt / serde re-parse the lexeme, dropping leading
        // zeros and the negative-zero sign). So preserve the raw token text here
        // rather than canonicalizing via `n.to_string()`; the numeric accessors
        // (`get_i64`, serde `ScalarType::Number`) already parse `raw`, so the
        // standalone semantic value is unchanged (`01` still reads as 1).
        if raw.parse::<i64>().is_ok() {
            return Ok(ScalarValue::number(raw.to_string()));
        }
        // f64 fallback for fractional / scientific forms — preserve the
        // original input text rather than f64-round-tripping (Lightbend
        // keeps the input form for fractions; round-trip would change
        // precision and surface non-canonical exponents).
        if let Ok(f) = raw.parse::<f64>() {
            // E19 (xx.hocon#97): a numeric literal whose magnitude overflows
            // f64 (`1e999`) is a parse error. Lightbend admits Infinity but
            // cannot render or re-parse it as a number; erroring at the parse
            // (as go always has via strconv.ParseFloat) is the documented
            // divergence. Underflow (`1e-400`) parses as 0 and stays accepted
            // — a number-shaped raw can never yield NaN, so only the infinite
            // case is checked.
            if f.is_infinite() {
                return Err((format!("invalid float \"{raw}\""), 0));
            }
            return Ok(ScalarValue::number(raw.to_string()));
        }
    }

    Ok(ScalarValue::string(raw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    fn parse(input: &str) -> AstNode {
        let tokens = tokenize(input).unwrap();
        parse_tokens(&tokens).unwrap()
    }

    fn fields(node: &AstNode) -> &[AstField] {
        match node {
            AstNode::Object { fields, .. } => fields,
            _ => panic!("expected object"),
        }
    }

    #[test]
    fn parses_empty_input() {
        // S3.1 (corrected, xx.hocon E10): an empty document is valid HOCON and
        // parses to the empty object per the HOCON.md L134-136 brace-omission
        // relaxation. Verify via the public `hocon::parse` API so the full
        // pipeline is exercised.
        let cfg = crate::parse("").expect("S3.1: hocon::parse(\"\") must return an empty config");
        let keys = cfg.keys();
        assert!(
            keys.is_empty(),
            "S3.1: empty input must produce an empty config, got keys {:?}",
            keys
        );
    }

    #[test]
    fn parses_key_equals_value() {
        let node = parse("host = \"localhost\"");
        let f = &fields(&node)[0];
        assert_eq!(f.key, vec!["host"]);
        assert!(matches!(f.value, AstNode::Scalar { .. }));
    }

    #[test]
    fn parses_key_colon_value() {
        let node = parse("port: 8080");
        assert_eq!(fields(&node)[0].key, vec!["port"]);
    }

    #[test]
    fn parses_dot_notation_keys() {
        let node = parse("server.host = \"localhost\"");
        assert_eq!(fields(&node)[0].key, vec!["server", "host"]);
    }

    #[test]
    fn does_not_split_quoted_keys() {
        let node = parse("\"a.b\" = 1");
        assert_eq!(fields(&node)[0].key, vec!["a.b"]);
    }

    #[test]
    fn parses_nested_objects() {
        let node = parse("server { host = \"localhost\" }");
        assert_eq!(fields(&node)[0].key, vec!["server"]);
        assert!(matches!(fields(&node)[0].value, AstNode::Object { .. }));
    }

    #[test]
    fn parses_arrays() {
        let node = parse("list = [1, 2, 3]");
        let val = &fields(&node)[0].value;
        if let AstNode::Array { items, .. } = val {
            assert_eq!(items.len(), 3);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn parses_boolean_and_null() {
        let node = parse("a = true\nb = false\nc = null");
        let fs = fields(&node);
        if let AstNode::Scalar { value, .. } = &fs[0].value {
            assert_eq!(value.value_type, ScalarType::Boolean);
            assert_eq!(value.raw, "true");
        } else {
            panic!("expected scalar");
        }
        if let AstNode::Scalar { value, .. } = &fs[1].value {
            assert_eq!(value.value_type, ScalarType::Boolean);
            assert_eq!(value.raw, "false");
        } else {
            panic!("expected scalar");
        }
        if let AstNode::Scalar { value, .. } = &fs[2].value {
            assert_eq!(value.value_type, ScalarType::Null);
        } else {
            panic!("expected scalar");
        }
    }

    #[test]
    fn parses_integer_scalars() {
        let node = parse("port = 8080");
        if let AstNode::Scalar { value, .. } = &fields(&node)[0].value {
            assert_eq!(value.value_type, ScalarType::Number);
            assert_eq!(value.raw, "8080");
        } else {
            panic!("expected scalar");
        }
    }

    #[test]
    fn parses_float_scalars() {
        let node = parse("ratio = 1.5");
        if let AstNode::Scalar { value, .. } = &fields(&node)[0].value {
            assert_eq!(value.value_type, ScalarType::Number);
            assert_eq!(value.raw, "1.5");
        } else {
            panic!("expected scalar");
        }
    }

    #[test]
    fn dot_prefix_is_string_not_number() {
        let node = parse("v = .33");
        if let AstNode::Scalar { value, .. } = &fields(&node)[0].value {
            assert_eq!(value.value_type, ScalarType::String);
            assert_eq!(value.raw, ".33");
        } else {
            panic!("expected scalar");
        }
    }

    #[test]
    fn parses_substitutions() {
        let node = parse("host = ${server.host}");
        if let AstNode::Substitution {
            segments, optional, ..
        } = &fields(&node)[0].value
        {
            let texts: Vec<&str> = segments.iter().map(|s| s.text.as_str()).collect();
            assert_eq!(texts, vec!["server", "host"]);
            assert!(!optional);
        } else {
            panic!("expected substitution");
        }
    }

    #[test]
    fn parses_optional_substitutions() {
        let node = parse("host = ${?server.host}");
        if let AstNode::Substitution { optional, .. } = &fields(&node)[0].value {
            assert!(optional);
        } else {
            panic!("expected substitution");
        }
    }

    #[test]
    fn parses_concat() {
        let node = parse("url = \"http://\"${host}\":8080\"");
        assert!(matches!(&fields(&node)[0].value, AstNode::Concat { .. }));
    }

    #[test]
    fn parses_plus_equals() {
        let node = parse("list += 1");
        assert!(fields(&node)[0].append);
    }

    #[test]
    fn parses_include_directive() {
        let node = parse("include \"other.conf\"");
        let f = &fields(&node)[0];
        assert!(f.key.is_empty());
        if let AstNode::Include { is_file, .. } = &f.value {
            assert!(!is_file, "bare include should have is_file=false");
        } else {
            panic!("expected Include");
        }
    }

    #[test]
    fn parses_include_file_syntax() {
        let node = parse("include file(\"other.conf\")");
        if let AstNode::Include { is_file, .. } = &fields(&node)[0].value {
            assert!(is_file, "file() include should have is_file=true");
        } else {
            panic!("expected Include");
        }
    }

    // ── S12.5: `include` reserved at start of key path (HOCON.md L570) ────────

    #[test]
    fn include_dot_key_is_parse_error() {
        // ir03: unquoted dotted form must be rejected
        assert!(matches!(
            parse_tokens(&tokenize("include.foo = 1").unwrap()),
            Err(ParseError { .. })
        ));
    }

    #[test]
    fn include_nested_object_body_is_parse_error() {
        // ir04: reservation applies uniformly inside object literals
        assert!(matches!(
            parse_tokens(&tokenize("a = { include.bar = 1 }").unwrap()),
            Err(ParseError { .. })
        ));
    }

    #[test]
    fn quoted_include_bypasses_reservation() {
        // ir06: "include" = 1 must succeed
        assert!(parse_tokens(&tokenize(r#""include" = 1"#).unwrap()).is_ok());
    }

    #[test]
    fn quoted_include_dotted_bypasses_reservation() {
        // ir11: "include".foo = 1 must succeed
        assert!(parse_tokens(&tokenize(r#""include".foo = 1"#).unwrap()).is_ok());
    }

    #[test]
    fn include_bare_equals_is_parse_error() {
        // ir01 regression guard (already handled via parse_include path)
        assert!(parse_tokens(&tokenize("include = 1").unwrap()).is_err());
    }

    #[test]
    fn include_plus_equals_is_parse_error() {
        // ir10: += separator form
        assert!(parse_tokens(&tokenize("include += [1]").unwrap()).is_err());
    }

    #[test]
    fn include_object_body_is_parse_error() {
        // ir13: object-body field write form
        assert!(parse_tokens(&tokenize("include { x = 1 }").unwrap()).is_err());
    }

    #[test]
    fn foo_include_non_initial_is_ok() {
        // ir07 regression guard: non-initial include is not reserved
        assert!(parse_tokens(&tokenize("foo.include = 1").unwrap()).is_ok());
    }
}
