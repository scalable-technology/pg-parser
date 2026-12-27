//! Names: the value of a name token, and which tokens are names (the
//! keyword classes of `gram.y`'s name nonterminals).

use super::{internal, Parser};
use crate::error::Result;
use crate::keywords::{KeywordInfo, KEYWORDS};
use crate::lexer::{Token, TokenKind};
use crate::protobuf::{KeywordKind, Token as PgToken};
use crate::values::ident;

impl Parser<'_> {
    /// The `func_name` that starts at the cursor, if one does: the token
    /// index just past it. gram.y's `func_name: type_function_name | ColId
    /// indirection`, where only names count: `check_func_name` rejects a
    /// subscript or `*` in the indirection. So it is one
    /// [`is_type_function_name`] token, or an [`is_col_id`] token and one or
    /// more `.attr_name` ([`is_col_label`]), and a `.*` or `[` ends it.
    ///
    /// A `func_name` is the type of a typed literal when a string, `$n` or
    /// `(` follows it (parser/typename.rs). Before anything else it is no
    /// `func_name`: a ColId (and its `.attr_name` parts) is a column
    /// reference, which parser/indirection.rs reads, and the oracle rejects
    /// a string or `$n` after that (`SELECT a[1] 'x'`, `SELECT a.* $1`,
    /// `SELECT coalesce 'x'`).
    pub(super) fn func_name_end(&self) -> Option<usize> {
        let first = self.tokens.get(self.pos)?;
        let mut end = self.pos + 1;
        while let (Some(dot), Some(attr)) = (self.tokens.get(end), self.tokens.get(end + 1)) {
            if dot.kind != TokenKind::Dot || !is_col_label(&attr.kind) {
                break;
            }
            end += 2;
        }
        let name = if end == self.pos + 1 {
            is_type_function_name(&first.kind)
        } else {
            is_col_id(&first.kind)
        };
        name.then_some(end)
    }

    /// gram.y's `any_name: ColId | ColId attrs` at the cursor, whose token
    /// the caller found to be a ColId ([`is_col_id`]), with `attrs: '.'
    /// attr_name | attrs '.' attr_name` (`attr_name` is a `ColLabel`, any
    /// keyword: [`is_col_label`]). Each name's value is
    /// [`Parser::name_value`]'s; the cursor ends past the last one.
    ///
    /// Every `.` is the name's: a `.` cannot follow an `any_name` in any
    /// rule that has one, so after a `.` a token that is no `ColLabel` is
    /// the oracle's syntax error at it (`SELECT a COLLATE c.` at the end,
    /// `c.*` at `*`, `c.nulls first` at `nulls`, which is `NULLS_LA`).
    /// `attrs` is left recursive, so this is a loop, and the name list
    /// adds no tree height.
    pub(super) fn parse_any_name(&mut self) -> Result<Vec<String>> {
        let Some(first) = self.peek().filter(|t| is_col_id(&t.kind)) else {
            return Err(internal(
                self.peek().map_or(self.sql.len(), |t| t.span.start),
                "any_name at a token that is no ColId",
            ));
        };
        let mut names = vec![self.take_name(first)?];
        while self.peek().is_some_and(|t| t.kind == TokenKind::Dot) {
            self.bump();
            match self.peek() {
                Some(attr) if is_col_label(&attr.kind) => names.push(self.take_name(attr)?),
                attr => return Err(self.syntax(attr)),
            }
        }
        Ok(names)
    }

    /// The name of the name token `token` at the cursor ([`Parser::name_value`]),
    /// and move past it.
    pub(super) fn take_name(&mut self, token: &Token) -> Result<String> {
        let name = self.name_value(token)?;
        self.bump();
        Ok(name)
    }

    /// The name a name token at the cursor stands for:
    /// - IDENT: downcased if it is not quoted, and cut to 63 bytes
    ///   ([`ident`], [`unicode`](crate::values::unicode));
    /// - a keyword that a name rule accepted: its `kwlist.h` name, which is
    ///   what `scan.l` hands the grammar (`GetScanKeyword`) and what the
    ///   keyword-list rules copy (`pstrdup($1)`). It is lowercase ASCII,
    ///   whatever the case in the SQL (`ABORT` is `abort`). An `_LA` token
    ///   has no `kwlist.h` entry, and no name rule accepts one;
    /// - the `N` of `N'...'`: the keyword NCHAR ([`name_token`]), `nchar`.
    pub(super) fn name_value(&self, token: &Token) -> Result<String> {
        let (text, start) = (token.text(self.sql), token.span.start);
        match token.kind {
            TokenKind::Ident => Ok(ident::ident(text)),
            TokenKind::QuotedIdent => ident::quoted_ident(text, start),
            TokenKind::UnicodeQuotedIdent => self.unicode_value(token),
            TokenKind::Keyword { token: id, .. } => keyword_entry(id)
                .map(|entry| entry.name.to_owned())
                .ok_or_else(|| internal(start, "a name value of an _LA token")),
            TokenKind::NationalChar => keyword_entry(PgToken::Nchar)
                .map(|entry| entry.name.to_owned())
                .ok_or_else(|| internal(start, "no kwlist.h entry for NCHAR")),
            _ => Err(internal(
                start,
                "a name value of a token that is not a name",
            )),
        }
    }

    /// The value [`base_tokens`](super::base_tokens) decoded for the `U&`
    /// token `token`, wherever it is: a `param_name` is read after its
    /// argument, with the cursor past it (`f(U&"q" => a)`). The tokens
    /// are in source order and none is empty, so its start finds its index.
    pub(super) fn unicode_value(&self, token: &Token) -> Result<String> {
        let start = token.span.start;
        self.tokens
            .binary_search_by_key(&start, |t| t.span.start)
            .ok()
            .and_then(|at| self.unicode.binary_search_by_key(&at, |(i, _)| *i).ok())
            .and_then(|i| self.unicode.get(i))
            .map(|(_, value)| value.clone())
            .ok_or_else(|| internal(token.span.start, "a U& token with no decoded value"))
    }
}

// Keyword classes: which tokens `gram.y`'s name nonterminals accept.
//
// Each predicate below is one production of `gram.y`'s "Name classification
// hierarchy" (vendored `third_party/postgresql/gram.y`, REL_17_4; libpg_query's
// patches do not touch these rules or the keyword lists). A token is one of:
// - IDENT: `Ident`, `QuotedIdent`, and `UnicodeQuotedIdent` (`base_yylex`
//   turns `U&"..."` into IDENT); every name nonterminal accepts IDENT;
// - a `kwlist.h` keyword, accepted when its category list is one the
//   production names (`unreserved_keyword`, `col_name_keyword`,
//   `type_func_name_keyword`, `reserved_keyword`), or, for `BareColLabel`,
//   when it is in `bare_label_keyword` (`KeywordInfo::bare_label`);
// - anything else, which no name nonterminal accepts.
//
// **`_LA` tokens are not names.** The lookahead filter rewrites `FORMAT`,
// `NOT`, `NULLS`, `WITH` and `WITHOUT` to `FORMAT_LA`, `NOT_LA`, `NULLS_LA`,
// `WITH_LA` and `WITHOUT_LA` and keeps the token's category. In `gram.y` an
// `_LA` token is its own terminal: the keyword lists name only the base
// tokens, so no list (and so no name nonterminal) holds an `_LA` token. The
// predicates therefore look a keyword up by its protobuf token id, which the
// filter changes, never by the category the token carries; an `_LA` id is in
// no `kwlist.h` entry and is rejected.
//
// Type names (parser/typename.rs, M2c-6) call `is_type_function_name` and
// `is_col_label`; column references and aliases (parser/expr.rs and
// parser/select.rs, M2c-8) call `is_col_id`, `is_col_label` and
// `is_bare_col_label`; an indirection's `attr_name` (parser/indirection.rs,
// M2c-9) calls `is_col_label`; a typed literal's `func_name` and a named
// argument's `param_name` (`Parser::func_name_end`, parser/typename.rs,
// M2c-11) call `is_type_function_name`, `is_col_id` and `is_col_label`.
// The start of an expression (parser/expr.rs, M2c-12) calls
// `is_type_func_name_keyword`. `is_non_reserved_word` is for later slices.

/// What a token is to `gram.y`'s name rules.
enum NameToken {
    /// IDENT: an identifier, `"..."` or `U&"..."`.
    Ident,
    /// One `kwlist.h` keyword, as its token id names it.
    Keyword(&'static KeywordInfo),
    /// Neither: a literal, an operator, an `_LA` token, ...
    Other,
}

/// What `kind` is to the name rules. The lexer's `NationalChar` (the `N`
/// of `N'...'`) is the keyword NCHAR: scan.l returns `N'x'` as `NCHAR` and
/// a string (`xnstart`), so gram.y reads `a.N'x'` as `a.nchar 'x'` and
/// `SELECT 1 N'x'` as `SELECT 1 nchar 'x'`. NCHAR is a col_name keyword, so
/// a ColId and a ColLabel; its name value is `nchar` ([`Parser::name_value`]).
fn name_token(kind: &TokenKind) -> NameToken {
    match kind {
        TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::UnicodeQuotedIdent => {
            NameToken::Ident
        }
        TokenKind::Keyword { token, .. } => {
            keyword_entry(*token).map_or(NameToken::Other, NameToken::Keyword)
        }
        TokenKind::NationalChar => {
            keyword_entry(PgToken::Nchar).map_or(NameToken::Other, NameToken::Keyword)
        }
        _ => NameToken::Other,
    }
}

/// The token id of the first `kwlist.h` keyword. `pg_query.proto` numbers the
/// keywords' tokens contiguously, `ABORT_P` (277) to `ZONE` (767), in an
/// order that is not quite `KEYWORDS`' name order (`ATOMIC` 301, `AT` 302).
const FIRST_KEYWORD_ID: i32 = PgToken::AbortP as i32;

/// `KEYWORDS` index by token id, from [`FIRST_KEYWORD_ID`], built at compile
/// time. An id that is no keyword's would hold `u16::MAX`; the tests check
/// that none does and that every entry is found.
static KEYWORD_BY_ID: [u16; KEYWORDS.len()] = keyword_by_id();

const fn keyword_by_id() -> [u16; KEYWORDS.len()] {
    let mut table = [u16::MAX; KEYWORDS.len()];
    let mut index = 0;
    while index < KEYWORDS.len() {
        // Out of range here is a compile error, never a run-time panic.
        table[(KEYWORDS[index].token as i32 - FIRST_KEYWORD_ID) as usize] = index as u16;
        index += 1;
    }
    table
}

/// The `kwlist.h` entry whose token id is `token`, if any. An `_LA` id
/// (768 to 772) is past the table, so it is none.
fn keyword_entry(token: PgToken) -> Option<&'static KeywordInfo> {
    let slot = usize::try_from(i32::from(token) - FIRST_KEYWORD_ID).ok()?;
    let index = KEYWORD_BY_ID.get(slot)?;
    KEYWORDS
        .get(usize::from(*index))
        .filter(|entry| entry.token == token)
}

/// Whether a token is IDENT or a keyword that `keyword` accepts.
fn accepts(kind: &TokenKind, keyword: impl Fn(&KeywordInfo) -> bool) -> bool {
    match name_token(kind) {
        NameToken::Ident => true,
        NameToken::Keyword(entry) => keyword(entry),
        NameToken::Other => false,
    }
}

/// `ColId: IDENT | unreserved_keyword | col_name_keyword`.
pub(super) fn is_col_id(kind: &TokenKind) -> bool {
    accepts(kind, |entry| {
        matches!(
            entry.kind,
            KeywordKind::UnreservedKeyword | KeywordKind::ColNameKeyword
        )
    })
}

/// `type_function_name: IDENT | unreserved_keyword | type_func_name_keyword`.
pub(super) fn is_type_function_name(kind: &TokenKind) -> bool {
    accepts(kind, |entry| {
        matches!(
            entry.kind,
            KeywordKind::UnreservedKeyword | KeywordKind::TypeFuncNameKeyword
        )
    })
}

/// `NonReservedWord: IDENT | unreserved_keyword | col_name_keyword |
/// type_func_name_keyword`.
pub(super) fn is_non_reserved_word(kind: &TokenKind) -> bool {
    accepts(kind, |entry| {
        matches!(
            entry.kind,
            KeywordKind::UnreservedKeyword
                | KeywordKind::ColNameKeyword
                | KeywordKind::TypeFuncNameKeyword
        )
    })
}

/// `ColLabel: IDENT | unreserved_keyword | col_name_keyword |
/// type_func_name_keyword | reserved_keyword`: every keyword.
pub(super) fn is_col_label(kind: &TokenKind) -> bool {
    accepts(kind, |entry| {
        matches!(
            entry.kind,
            KeywordKind::UnreservedKeyword
                | KeywordKind::ColNameKeyword
                | KeywordKind::TypeFuncNameKeyword
                | KeywordKind::ReservedKeyword
        )
    })
}

/// `BareColLabel: IDENT | bare_label_keyword`, whatever the category.
pub(super) fn is_bare_col_label(kind: &TokenKind) -> bool {
    accepts(kind, |entry| entry.bare_label)
}

/// Whether a token is a `type_func_name_keyword`: a keyword that is a
/// `type_function_name` (so a `func_name`) but no `ColId`, so at the start
/// of an expression it can only begin a `func_name` (parser/expr.rs).
pub(super) fn is_type_func_name_keyword(kind: &TokenKind) -> bool {
    matches!(name_token(kind), NameToken::Keyword(entry) if entry.kind == KeywordKind::TypeFuncNameKeyword)
}

/// Whether a token is a `reserved_keyword` from `kwlist.h` (excluding `_LA`
/// lookahead tokens, which have no `kwlist.h` entry and are never names).
pub(super) fn is_reserved_keyword(kind: &TokenKind) -> bool {
    matches!(name_token(kind), NameToken::Keyword(entry) if entry.kind == KeywordKind::ReservedKeyword)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Predicate = fn(&TokenKind) -> bool;

    const NONTERMINALS: [(&str, Predicate); 5] = [
        ("ColId", is_col_id),
        ("type_function_name", is_type_function_name),
        ("NonReservedWord", is_non_reserved_word),
        ("ColLabel", is_col_label),
        ("BareColLabel", is_bare_col_label),
    ];

    fn keyword_token(entry: &KeywordInfo) -> TokenKind {
        TokenKind::Keyword {
            kind: entry.kind,
            token: entry.token,
        }
    }

    #[test]
    fn keyword_entry_finds_every_keyword() {
        assert_eq!(KEYWORDS.len(), 491);
        assert!(KEYWORD_BY_ID.iter().all(|&index| index != u16::MAX));
        for entry in KEYWORDS {
            assert_eq!(keyword_entry(entry.token), Some(entry));
        }
        for token in [
            PgToken::Nul,
            PgToken::Ident,
            PgToken::FormatLa,
            PgToken::Uminus,
        ] {
            assert_eq!(keyword_entry(token), None, "{token:?}");
        }
    }

    /// The oracle's name_grammar tests check these category combinations
    /// against gram.y; this half checks the private predicates for every keyword.
    #[test]
    fn predicates_match_keyword_categories() {
        for entry in KEYWORDS {
            let unreserved = entry.kind == KeywordKind::UnreservedKeyword;
            let col_name = entry.kind == KeywordKind::ColNameKeyword;
            let type_func_name = entry.kind == KeywordKind::TypeFuncNameKeyword;
            let reserved = entry.kind == KeywordKind::ReservedKeyword;
            let expected = [
                unreserved || col_name,
                unreserved || type_func_name,
                unreserved || col_name || type_func_name,
                unreserved || col_name || type_func_name || reserved,
                entry.bare_label,
            ];
            for ((nonterminal, predicate), expected) in NONTERMINALS.into_iter().zip(expected) {
                assert_eq!(
                    predicate(&keyword_token(entry)),
                    expected,
                    "{nonterminal} and keyword {}",
                    entry.name
                );
            }
        }
    }

    #[test]
    fn accept_counts() {
        let count = |predicate: Predicate| {
            KEYWORDS
                .iter()
                .filter(|entry| predicate(&keyword_token(entry)))
                .count()
        };
        let counts: Vec<usize> = NONTERMINALS.iter().map(|(_, p)| count(*p)).collect();
        // 327 unreserved, 63 col_name, 23 type_func_name, 78 reserved; 452
        // bare labels.
        assert_eq!(counts, [390, 350, 413, 491, 452]);
    }

    /// The oracle checks this category against gram.y's keyword list.
    /// This predicate accepts its keywords, and no IDENT or other token.
    #[test]
    fn type_func_name_keywords_match_category() {
        for entry in KEYWORDS {
            assert_eq!(
                is_type_func_name_keyword(&keyword_token(entry)),
                entry.kind == KeywordKind::TypeFuncNameKeyword,
                "{}",
                entry.name
            );
        }
        for kind in [
            TokenKind::Ident,
            TokenKind::QuotedIdent,
            TokenKind::UnicodeQuotedIdent,
            TokenKind::StringLiteral,
        ] {
            assert!(!is_type_func_name_keyword(&kind), "{kind:?}");
        }
    }

    #[test]
    fn ident_tokens_are_every_name() {
        for kind in [
            TokenKind::Ident,
            TokenKind::QuotedIdent,
            TokenKind::UnicodeQuotedIdent,
        ] {
            for (nonterminal, predicate) in NONTERMINALS {
                assert!(predicate(&kind), "{nonterminal} accepts {kind:?}");
            }
        }
    }

    #[test]
    fn other_tokens_are_no_name() {
        for kind in [
            TokenKind::StringLiteral,
            TokenKind::UnicodeStringLiteral,
            TokenKind::DollarQuotedString,
            TokenKind::IntegerLiteral,
            TokenKind::Param(1),
            TokenKind::Operator,
            TokenKind::LParen,
            TokenKind::Other(b'!'),
            TokenKind::CComment,
        ] {
            for (nonterminal, predicate) in NONTERMINALS {
                assert!(!predicate(&kind), "{nonterminal} rejects {kind:?}");
            }
        }
    }

    /// The `N` of `N'...'` is the keyword NCHAR to every name rule, as
    /// scan.l makes it: the same verdict as the NCHAR keyword token.
    #[test]
    fn national_char_is_the_nchar_keyword() {
        let nchar = keyword_entry(PgToken::Nchar).expect("NCHAR is a keyword");
        assert_eq!(nchar.name, "nchar");
        for (nonterminal, predicate) in NONTERMINALS {
            assert_eq!(
                predicate(&TokenKind::NationalChar),
                predicate(&keyword_token(nchar)),
                "{nonterminal}"
            );
        }
        assert!(is_col_label(&TokenKind::NationalChar));
        assert!(!is_type_function_name(&TokenKind::NationalChar));
    }

    /// An `_LA` token keeps its base keyword's category, but `gram.y`'s lists
    /// name only the base token, so no name nonterminal accepts it.
    #[test]
    fn la_tokens_are_no_name() {
        let rewrites = [
            (PgToken::Format, PgToken::FormatLa),
            (PgToken::Not, PgToken::NotLa),
            (PgToken::NullsP, PgToken::NullsLa),
            (PgToken::With, PgToken::WithLa),
            (PgToken::Without, PgToken::WithoutLa),
        ];
        for (base, la) in rewrites {
            let entry = keyword_entry(base).expect("base keyword");
            let rewritten = TokenKind::Keyword {
                kind: entry.kind,
                token: la,
            };
            assert!(
                is_col_label(&keyword_token(entry)),
                "{} is a ColLabel",
                entry.name
            );
            for (nonterminal, predicate) in NONTERMINALS {
                assert!(!predicate(&rewritten), "{nonterminal} rejects {la:?}");
            }
        }
    }
}
