//! `scorium-core`: source handling, spans, the lexer, the parser, the
//! AST, typed literal values, and syntax diagnostics for the Scorium
//! configuration language. Application-independent -- nothing here knows
//! what a valid node or key is for any particular host.

pub mod ast;
pub mod diagnostic;
pub mod entry;
pub mod lexer;
pub mod parser;
pub mod source;
pub mod span;
pub mod stack;
pub mod token;
pub mod value;

pub use ast::Document;
pub use diagnostic::SyntaxError;
pub use source::Source;
pub use span::{Span, Spanned};
pub use value::{ColorValue, DurationUnit, DurationValue, Value};

/// The Scorium language revision implemented by this workspace.
pub const SCORIUM_LANGUAGE_VERSION: &str = "0.2.1";

/// The default limit on syntax nesting (spec section 6), see
/// [`parse_with_nesting_limit`].
pub const DEFAULT_MAX_NESTING_DEPTH: usize = 256;

/// Lexes and parses `source`'s text into a [`Document`], with the default
/// nesting limit.
pub fn parse(source: &Source) -> Result<Document, SyntaxError> {
    parse_with_nesting_limit(source, DEFAULT_MAX_NESTING_DEPTH)
}

/// Lexes and parses `source`'s text, raising
/// `scorium::parse::nesting_too_deep` instead of exhausting the stack
/// when constructs nest deeper than `max_nesting_depth`. Node, function
/// and control-flow bodies, lists, call argument lists, parentheses,
/// unary operands and binary operands each open one level, so
/// `1 + 2 + 3` uses two.
pub fn parse_with_nesting_limit(source: &Source, max_nesting_depth: usize) -> Result<Document, SyntaxError> {
    let tokens = lexer::tokenize(source.text())?;
    parser::parse(source.text(), tokens, max_nesting_depth)
}
