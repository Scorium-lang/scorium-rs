//! Recursive-descent parser: tokens -> [`ast::Document`].
//!
//! The one non-obvious design point is how a leaf's value decides between
//! "a single bare token" (a literal, possibly with `$` interpolation) and
//! "a real expression" (Pratt-parsed, where `$name`/`@name` are errors):
//! it looks at whether the token *after* the first one continues an
//! expression (an operator, or `(` for a call). One token with no
//! continuation is always a value; anything else goes through full
//! expression parsing. See `docs/GRAMMAR.md`.

use crate::ast::*;
use crate::diagnostic::SyntaxError;
use crate::span::Span;
use crate::token::{CommentStyle, Token, TokenKind};

pub fn parse(src: &str, tokens: Vec<Token>, max_depth: usize) -> Result<Document, SyntaxError> {
    Parser::new(src, tokens, max_depth).parse_document()
}

/// Nesting is tracked two ways (spec section 6, Nesting depth). `depth`
/// counts the levels open around the construct being parsed and is
/// checked on the way down, which keeps recursion bounded. `height` is
/// the number of levels inside the expression most recently parsed;
/// it covers left-nested binary chains (`1 + 2 + 3`), which the
/// precedence loop builds without recursing.
struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    max_depth: usize,
    height: usize,
}

/// Left binding power shared by all comparison operators.
const COMPARISON_BP: u8 = 5;

/// The keywords that begin a statement, as opposed to a node/leaf name.
fn statement_keyword(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::If
            | TokenKind::For
            | TokenKind::While
            | TokenKind::Local
            | TokenKind::Return
            | TokenKind::Fn
            | TokenKind::Script
            | TokenKind::Include
    )
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, tokens: Vec<Token>, max_depth: usize) -> Self {
        Self { src, tokens, pos: 0, depth: 0, max_depth, height: 0 }
    }

    /// Opens one nesting level at `span`.
    fn enter(&mut self, span: Span) -> Result<(), SyntaxError> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(SyntaxError::NestingTooDeep { limit: self.max_depth, span });
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    /// Checks an expression of `height` levels built at the current depth.
    fn check_height(&self, height: usize, span: Span) -> Result<(), SyntaxError> {
        if self.depth + height > self.max_depth {
            return Err(SyntaxError::NestingTooDeep { limit: self.max_depth, span });
        }
        Ok(())
    }

    // -- low-level token access ------------------------------------------

    fn last_index(&self) -> usize {
        self.tokens.len() - 1
    }

    /// The index of the first non-comment token at or after `from`.
    fn sig(&self, from: usize) -> usize {
        let mut i = from.min(self.last_index());
        while i < self.last_index() && self.tokens[i].kind.is_comment() {
            i += 1;
        }
        i
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.sig(self.pos)]
    }

    fn peek2(&self) -> &Token {
        let i = self.sig(self.pos);
        &self.tokens[self.sig(i + 1)]
    }

    fn current_span(&self) -> Span {
        self.peek().span
    }

    fn bump(&mut self) -> Token {
        let i = self.sig(self.pos);
        let tok = self.tokens[i].clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos = i + 1;
        } else {
            self.pos = i;
        }
        tok
    }

    fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    fn expect(&mut self, kind: TokenKind, expected: &str) -> Result<Token, SyntaxError> {
        if self.check(&kind) {
            Ok(self.bump())
        } else if matches!(self.peek().kind, TokenKind::Eof) {
            Err(SyntaxError::UnexpectedEof { context: expected.to_string(), span: self.current_span() })
        } else {
            Err(SyntaxError::UnexpectedToken {
                expected: expected.to_string(),
                found: self.peek().kind.describe(),
                span: self.current_span(),
            })
        }
    }

    /// Consumes a name (node/leaf/variable/function identifier),
    /// producing a friendly error if a reserved word appears instead.
    fn expect_name(&mut self, context: &str) -> Result<(String, Span), SyntaxError> {
        let tok = self.peek().clone();
        match &tok.kind {
            TokenKind::BareWord(w) => {
                self.bump();
                Ok((w.clone(), tok.span))
            }
            other if statement_keyword(other) || matches!(other, TokenKind::Else | TokenKind::Elseif | TokenKind::End) => {
                Err(SyntaxError::ReservedWord { keyword: other.describe(), span: tok.span })
            }
            TokenKind::Eof => Err(SyntaxError::UnexpectedEof { context: context.to_string(), span: tok.span }),
            other => Err(SyntaxError::UnexpectedToken { expected: context.to_string(), found: other.describe(), span: tok.span }),
        }
    }

    fn same_line(&self, end: u32, start: u32) -> bool {
        let (end, start) = (end as usize, start as usize);
        if end > start || end > self.src.len() || start > self.src.len() {
            return true;
        }
        !self.src[end..start].contains('\n')
    }

    fn to_comment(tok: &Token) -> Comment {
        let TokenKind::Comment(text, style) = &tok.kind else { unreachable!("to_comment called on a non-comment token") };
        Comment { text: text.clone(), block: matches!(style, CommentStyle::Block), span: tok.span }
    }

    /// If the very next raw token is a comment on the same line as
    /// `prev_end`, attaches it as `items.last_mut()`'s trailing comment.
    fn attach_trailing(&mut self, items: &mut [Item]) {
        let Some(last) = items.last_mut() else { return };
        if last.trivia.trailing.is_some() {
            return;
        }
        if self.pos > self.last_index() {
            return;
        }
        let tok = &self.tokens[self.pos];
        if tok.kind.is_comment() && self.same_line(last.span.end, tok.span.start) {
            last.trivia.trailing = Some(Self::to_comment(tok));
            self.pos += 1;
        }
    }

    /// Consumes every consecutive raw comment token from the current
    /// position, to be attached as the next item's leading comments.
    fn collect_leading(&mut self) -> Vec<Comment> {
        let mut out = Vec::new();
        while self.pos <= self.last_index() && self.tokens[self.pos].kind.is_comment() {
            out.push(Self::to_comment(&self.tokens[self.pos]));
            self.pos += 1;
        }
        out
    }

    // -- top level --------------------------------------------------------

    fn parse_document(&mut self) -> Result<Document, SyntaxError> {
        let mut items = Vec::new();
        // The blank-line boundary is the end of the previous item, so the
        // gap between two items is what gets measured, never the span of
        // the item itself.
        let mut boundary = 0u32;
        loop {
            self.attach_trailing(&mut items);
            let leading = self.collect_leading();
            if matches!(self.peek().kind, TokenKind::Eof) {
                return Ok(Document { items, trailing: leading });
            }
            let next_start = leading.first().map(|c| c.span.start).unwrap_or_else(|| self.peek().span.start);
            // The output never starts with a blank line.
            let blank = !items.is_empty() && self.has_blank_line(boundary, next_start);
            items.push(self.parse_item(leading, blank)?);
            boundary = items.last().unwrap().span.end;
            self.check_item_end(boundary)?;
        }
    }

    /// An item ends at the end of its line (spec section 1). On the same
    /// line after it only a comment, the `}` closing the enclosing body, or
    /// `end`/`else`/`elseif` may follow, so `a = 1 b = 2` is an error.
    fn check_item_end(&self, item_end: u32) -> Result<(), SyntaxError> {
        let next = &self.tokens[self.pos.min(self.last_index())];
        if next.kind.is_comment() || !self.same_line(item_end, next.span.start) {
            return Ok(());
        }
        match next.kind {
            TokenKind::RBrace | TokenKind::End | TokenKind::Else | TokenKind::Elseif | TokenKind::Eof => Ok(()),
            ref other => Err(SyntaxError::UnexpectedToken {
                expected: "a new line before the next item".into(),
                found: other.describe(),
                span: next.span,
            }),
        }
    }

    /// Parses items until one of `stop` is the current token, returning
    /// the items and any comments trailing the last one (dangling
    /// comments right before the closing keyword/brace). Those are also
    /// kept on the last item's [`Trivia::closing`] for the formatter.
    fn parse_block(&mut self, stop: &[TokenKind]) -> Result<(Vec<Item>, Vec<Comment>), SyntaxError> {
        crate::stack::grow(|| self.parse_block_guarded(stop))
    }

    fn parse_block_guarded(&mut self, stop: &[TokenKind]) -> Result<(Vec<Item>, Vec<Comment>), SyntaxError> {
        self.enter(self.current_span())?;
        let block = self.parse_block_items(stop);
        self.leave();
        block
    }

    fn parse_block_items(&mut self, stop: &[TokenKind]) -> Result<(Vec<Item>, Vec<Comment>), SyntaxError> {
        let mut items: Vec<Item> = Vec::new();
        let mut boundary = self.tokens[self.pos.min(self.last_index())].span.start;
        loop {
            self.attach_trailing(&mut items);
            let leading = self.collect_leading();
            if stop.iter().any(|k| self.check(k)) || matches!(self.peek().kind, TokenKind::Eof) {
                if let (Some(last), Some(first)) = (items.last_mut(), leading.first()) {
                    last.trivia.blank_line_before_closing = self.has_blank_line(boundary, first.span.start);
                    last.trivia.closing = leading.clone();
                }
                return Ok((items, leading));
            }
            let next_start = leading.first().map(|c| c.span.start).unwrap_or_else(|| self.peek().span.start);
            let blank = self.has_blank_line(boundary, next_start);
            items.push(self.parse_item(leading, blank)?);
            boundary = items.last().unwrap().span.end;
            self.check_item_end(boundary)?;
        }
    }

    /// Does the source contain a blank line (2+ newlines) between byte
    /// offsets `start` and `end`? Used to decide `Trivia::blank_line_before`.
    fn has_blank_line(&self, start: u32, end: u32) -> bool {
        let (start, end) = (start as usize, end as usize);
        if start >= end || end > self.src.len() {
            return false;
        }
        self.src[start..end].matches('\n').count() >= 2
    }

    fn parse_item(&mut self, leading: Vec<Comment>, blank_line_before: bool) -> Result<Item, SyntaxError> {
        let start = self.current_span();
        let kind = match &self.peek().kind {
            TokenKind::At => self.parse_vardef()?,
            TokenKind::If => self.parse_if()?,
            TokenKind::For => self.parse_for()?,
            TokenKind::While => self.parse_while()?,
            TokenKind::Local => self.parse_local()?,
            TokenKind::Return => self.parse_return()?,
            TokenKind::Fn => self.parse_fndef()?,
            TokenKind::Script => self.parse_script()?,
            TokenKind::Include => self.parse_include()?,
            TokenKind::BareWord(_) => self.parse_leaf_node_or_call()?,
            TokenKind::Eof => {
                return Err(SyntaxError::UnexpectedEof { context: "a node, leaf, or statement".into(), span: start })
            }
            other => {
                return Err(SyntaxError::UnexpectedToken {
                    expected: "a node, leaf, or statement".into(),
                    found: other.describe(),
                    span: start,
                })
            }
        };
        let end = self.tokens[self.pos.saturating_sub(1).min(self.last_index())].span;
        let span = start.join(end);
        Ok(Item { kind, span, trivia: Trivia { leading, blank_line_before, ..Trivia::default() } })
    }

    // -- statements ---------------------------------------------------------

    fn parse_vardef(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // @
        let (name, name_span) = self.expect_name("a variable name after `@`")?;
        self.expect(TokenKind::Eq, "`=` after the variable name")?;
        let value = self.parse_value()?;
        Ok(ItemKind::VarDef(VarDef { name, name_span, value }))
    }

    fn parse_if(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // if
        let cond = self.parse_condition()?;
        self.expect_then()?;
        let (then_body, _) = self.parse_block(&[TokenKind::Elseif, TokenKind::Else, TokenKind::End])?;
        let mut elifs = Vec::new();
        while self.check(&TokenKind::Elseif) {
            self.bump();
            let c = self.parse_condition()?;
            self.expect_then()?;
            let (body, _) = self.parse_block(&[TokenKind::Elseif, TokenKind::Else, TokenKind::End])?;
            elifs.push((c, body));
        }
        let else_body = if self.check(&TokenKind::Else) {
            self.bump();
            Some(self.parse_block(&[TokenKind::End])?.0)
        } else {
            None
        };
        self.expect(TokenKind::End, "`end`")?;
        Ok(ItemKind::If(IfStmt { cond, then_body, elifs, else_body }))
    }

    /// `then` isn't its own token kind (it behaves like a keyword only
    /// here); accepted as a bare word so it doesn't need a dedicated
    /// `TokenKind` variant used nowhere else in the grammar.
    fn expect_then(&mut self) -> Result<(), SyntaxError> {
        match &self.peek().kind {
            TokenKind::BareWord(w) if w == "then" => {
                self.bump();
                Ok(())
            }
            TokenKind::Eof => Err(SyntaxError::UnexpectedEof { context: "`then`".into(), span: self.current_span() }),
            other => Err(SyntaxError::UnexpectedToken {
                expected: "`then`".into(),
                found: other.describe(),
                span: self.current_span(),
            }),
        }
    }

    fn parse_for(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // for
        let (var, var_span) = self.expect_name("a loop variable name")?;
        self.expect(TokenKind::Eq, "`=` after the loop variable")?;
        let start = self.parse_condition()?;
        self.expect(TokenKind::Comma, "`,` between the loop bounds")?;
        let stop = self.parse_condition()?;
        let step = if self.check(&TokenKind::Comma) {
            self.bump();
            Some(self.parse_condition()?)
        } else {
            None
        };
        self.expect(TokenKind::Do, "`do`")?;
        let (body, _) = self.parse_block(&[TokenKind::End])?;
        self.expect(TokenKind::End, "`end`")?;
        Ok(ItemKind::For(ForStmt { var, var_span, start, stop, step, body }))
    }

    fn parse_while(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // while
        let cond = self.parse_condition()?;
        self.expect(TokenKind::Do, "`do`")?;
        let (body, _) = self.parse_block(&[TokenKind::End])?;
        self.expect(TokenKind::End, "`end`")?;
        Ok(ItemKind::While(WhileStmt { cond, body }))
    }

    fn parse_local(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // local
        let (name, name_span) = self.expect_name("a local variable name")?;
        self.expect(TokenKind::Eq, "`=` after the local variable name")?;
        let value = self.parse_value()?;
        Ok(ItemKind::Local(LocalStmt { name, name_span, value }))
    }

    /// `return` takes its value only from the same line: a newline, a
    /// comment, `}`, `end`, `else`, `elseif` or the end of input after it
    /// means no value (spec section 1).
    fn parse_return(&mut self) -> Result<ItemKind, SyntaxError> {
        let keyword = self.bump(); // return
        let next = &self.tokens[self.pos.min(self.last_index())];
        let ends_statement = next.kind.is_comment()
            || !self.same_line(keyword.span.end, next.span.start)
            || matches!(next.kind, TokenKind::RBrace | TokenKind::End | TokenKind::Else | TokenKind::Elseif | TokenKind::Eof);
        let value = if ends_statement { None } else { Some(self.parse_value()?) };
        Ok(ItemKind::Return(ReturnStmt { value }))
    }

    fn parse_fndef(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // fn
        let (name, name_span) = self.expect_name("a function name")?;
        self.expect(TokenKind::LParen, "`(` after the function name")?;
        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let (p, _) = self.expect_name("a parameter name")?;
                params.push(p);
                if self.check(&TokenKind::Comma) {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen, "`)` after the parameter list")?;
        self.expect(TokenKind::LBrace, "`{` to start the function body")?;
        let (body, _) = self.parse_block(&[TokenKind::RBrace])?;
        self.expect(TokenKind::RBrace, "`}` to close the function body")?;
        Ok(ItemKind::FnDef(FnDef { name, name_span, params, body }))
    }

    /// `script { ... }`: the lexer supplies one raw-body token whose span
    /// was found with Lua-aware brace balancing. The original source slice
    /// is retained byte-for-byte and never parsed as Scorium syntax.
    fn parse_script(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // script
        self.expect(TokenKind::LBrace, "`{` to start the script body")?;
        let body = self.expect(TokenKind::ScriptBody, "a script body")?;
        self.expect(TokenKind::RBrace, "`}` to close the `script` body")?;
        let raw = self.src[body.span.as_range()].to_string();
        Ok(ItemKind::Script(ScriptBlock { raw, inner_span: body.span }))
    }

    fn parse_include(&mut self) -> Result<ItemKind, SyntaxError> {
        self.bump(); // include
        let path_span = self.current_span();
        let path = self.parse_str_value("an include path")?;
        Ok(ItemKind::Include(IncludeStmt { path, path_span }))
    }

    /// A bare identifier starts either a node (`name { }` / `name header
    /// { }`), a leaf (`name = value`), or a call statement (`name(args)`,
    /// e.g. invoking a `fn`).
    fn parse_leaf_node_or_call(&mut self) -> Result<ItemKind, SyntaxError> {
        let (name, name_span) = self.expect_name("a node or leaf name")?;
        match &self.peek().kind {
            TokenKind::LBrace => {
                self.bump();
                let (body, _) = self.parse_block(&[TokenKind::RBrace])?;
                let close = self.expect(TokenKind::RBrace, "`}` to close the node body")?;
                Ok(ItemKind::Node(NodeDecl {
                    name,
                    name_span,
                    header: None,
                    header_span: None,
                    body,
                    body_span: name_span.join(close.span),
                }))
            }
            TokenKind::Eq => {
                self.bump();
                let value = self.parse_value()?;
                Ok(ItemKind::Leaf(LeafDecl { key: name, key_span: name_span, value }))
            }
            TokenKind::LParen => {
                let callee = Expr::new(ExprKind::Ident(name), name_span);
                let call = self.parse_call_from(callee)?;
                Ok(ItemKind::Call(call))
            }
            TokenKind::BareWord(_) | TokenKind::QuotedString(_) if matches!(self.peek2().kind, TokenKind::LBrace) => {
                let header_tok = self.bump();
                let header = match header_tok.kind {
                    TokenKind::BareWord(w) => HeaderValue::Bare(w),
                    TokenKind::QuotedString(s) => HeaderValue::Quoted(s),
                    _ => unreachable!(),
                };
                self.bump(); // {
                let (body, _) = self.parse_block(&[TokenKind::RBrace])?;
                let close = self.expect(TokenKind::RBrace, "`}` to close the node body")?;
                Ok(ItemKind::Node(NodeDecl {
                    name,
                    name_span,
                    header: Some(header),
                    header_span: Some(header_tok.span),
                    body,
                    body_span: name_span.join(close.span),
                }))
            }
            TokenKind::Eof => Err(SyntaxError::UnexpectedEof {
                context: "`{` (a node), `=` (a leaf), or `(` (a call) after this name".into(),
                span: self.current_span(),
            }),
            other => Err(SyntaxError::UnexpectedToken {
                expected: "`{` (a node), `=` (a leaf), or `(` (a call)".into(),
                found: other.describe(),
                span: self.current_span(),
            }),
        }
    }

    // -- values & expressions ------------------------------------------------

    /// Parses a value position: a leaf's value, a list element, or a call
    /// argument. Single bare token with no continuation -> a plain value
    /// (string/number/etc, `$name` allowed); anything else -> a full
    /// expression (`$name` and `@name` are errors there). See
    /// [`Self::parse_condition`] for why conditions/loop bounds differ.
    fn parse_value(&mut self) -> Result<Expr, SyntaxError> {
        // A list goes through the expression parser so it can be an
        // operand (`[1] ~= nil`); its items are still value positions.
        if !self.check(&TokenKind::LBracket) && !self.peek2().kind.continues_expression() {
            if let Some(expr) = self.try_parse_single_token_value()? {
                self.height = 0;
                return Ok(expr);
            }
        }
        self.parse_expr_bp(0)
    }

    /// `if`/`while` conditions and `for` loop bounds are computational
    /// positions, not declarative data: a bare word there means "look up
    /// this variable" (`if debug then`), not "the literal string
    /// `debug`". So, unlike [`Self::parse_value`], this always goes
    /// through full expression parsing rather than the single-token
    /// bare-string fast path.
    fn parse_condition(&mut self) -> Result<Expr, SyntaxError> {
        self.parse_expr_bp(0)
    }

    fn try_parse_single_token_value(&mut self) -> Result<Option<Expr>, SyntaxError> {
        let tok = self.peek().clone();
        let expr = match &tok.kind {
            TokenKind::Int(n) => Expr::new(ExprKind::Int(*n), tok.span),
            TokenKind::Float(n) => Expr::new(ExprKind::Float(*n), tok.span),
            TokenKind::True => Expr::new(ExprKind::Bool(true), tok.span),
            TokenKind::False => Expr::new(ExprKind::Bool(false), tok.span),
            TokenKind::Nil => Expr::new(ExprKind::Nil, tok.span),
            TokenKind::ColorLit(hex) => Expr::new(ExprKind::Color(hex.clone()), tok.span),
            TokenKind::DurationLit(n, u) => Expr::new(ExprKind::Duration(*n, u.clone()), tok.span),
            TokenKind::QuotedString(s) => Expr::new(ExprKind::Str(StrLit::Quoted(s.clone())), tok.span),
            TokenKind::BareWord(w) => classify_bare_word(w, tok.span, false)?,
            TokenKind::LBracket => return Ok(Some(self.parse_list()?)),
            _ => return Ok(None),
        };
        self.bump();
        Ok(Some(expr))
    }

    fn parse_list(&mut self) -> Result<Expr, SyntaxError> {
        let open = self.expect(TokenKind::LBracket, "`[`")?;
        self.enter(open.span)?;
        let mut items = Vec::new();
        let mut height = 0;
        if !self.check(&TokenKind::RBracket) {
            loop {
                items.push(self.parse_value()?);
                height = height.max(self.height);
                if self.check(&TokenKind::Comma) {
                    self.bump();
                    if self.check(&TokenKind::RBracket) {
                        break; // trailing comma
                    }
                } else {
                    break;
                }
            }
        }
        let close = self.expect(TokenKind::RBracket, "`]` to close the list")?;
        self.leave();
        self.height = height + 1;
        Ok(Expr::new(ExprKind::List(items), open.span.join(close.span)))
    }

    fn parse_str_value(&mut self, context: &str) -> Result<StrLit, SyntaxError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::QuotedString(s) => {
                self.bump();
                Ok(StrLit::Quoted(s))
            }
            TokenKind::BareWord(w) => {
                self.bump();
                Ok(parse_interpolated(&w, tok.span))
            }
            TokenKind::Eof => Err(SyntaxError::UnexpectedEof { context: context.to_string(), span: tok.span }),
            other => Err(SyntaxError::UnexpectedToken { expected: context.to_string(), found: other.describe(), span: tok.span }),
        }
    }

    fn binop(kind: &TokenKind) -> Option<(BinOp, u8, u8)> {
        Some(match kind {
            TokenKind::Or => (BinOp::Or, 1, 2),
            TokenKind::And => (BinOp::And, 3, 4),
            TokenKind::EqEq => (BinOp::Eq, COMPARISON_BP, 6),
            TokenKind::NotEq => (BinOp::NotEq, COMPARISON_BP, 6),
            TokenKind::Lt => (BinOp::Lt, COMPARISON_BP, 6),
            TokenKind::Gt => (BinOp::Gt, COMPARISON_BP, 6),
            TokenKind::LtEq => (BinOp::LtEq, COMPARISON_BP, 6),
            TokenKind::GtEq => (BinOp::GtEq, COMPARISON_BP, 6),
            TokenKind::Plus => (BinOp::Add, 7, 8),
            TokenKind::Minus => (BinOp::Sub, 7, 8),
            TokenKind::Star => (BinOp::Mul, 9, 10),
            TokenKind::Slash => (BinOp::Div, 9, 10),
            TokenKind::Percent => (BinOp::Mod, 9, 10),
            _ => return None,
        })
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<Expr, SyntaxError> {
        crate::stack::grow(|| self.parse_expr_bp_guarded(min_bp))
    }

    fn parse_expr_bp_guarded(&mut self, min_bp: u8) -> Result<Expr, SyntaxError> {
        let mut lhs = self.parse_unary()?;
        let mut height = self.height;
        // Comparisons are non-associative: `1 < 2 < 3` is an error, not
        // `(1 < 2) < 3`. A parenthesized comparison operand is fine.
        let mut compared = false;
        while let Some((op, l_bp, r_bp)) = Self::binop(&self.peek().kind) {
            if l_bp < min_bp {
                break;
            }
            let is_comparison = l_bp == COMPARISON_BP;
            if is_comparison && compared {
                return Err(SyntaxError::UnexpectedToken {
                    expected: "the end of the comparison (comparisons do not chain; add parentheses)".into(),
                    found: self.peek().kind.describe(),
                    span: self.current_span(),
                });
            }
            compared = is_comparison;
            let op_token = self.bump();
            // Both operands sit one level inside the operator.
            self.enter(op_token.span)?;
            let rhs = self.parse_expr_bp(r_bp)?;
            self.leave();
            height = height.max(self.height) + 1;
            self.check_height(height, op_token.span)?;
            let span = lhs.span.join(rhs.span);
            lhs = Expr::new(ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span);
        }
        self.height = height;
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, SyntaxError> {
        crate::stack::grow(|| self.parse_unary_guarded())
    }

    fn parse_unary_guarded(&mut self) -> Result<Expr, SyntaxError> {
        match &self.peek().kind {
            TokenKind::Minus | TokenKind::Not => {
                let t = self.bump();
                let op = if t.kind == TokenKind::Minus { UnOp::Neg } else { UnOp::Not };
                self.enter(t.span)?;
                let operand = self.parse_unary()?;
                self.leave();
                self.height += 1;
                let span = t.span.join(operand.span);
                Ok(Expr::new(ExprKind::Unary(op, Box::new(operand)), span))
            }
            _ => self.parse_postfix(),
        }
    }

    /// A primary followed by any chain of calls and member suffixes:
    /// `c.darken(0.5).lighten(0.5)`, `(c).darken(1)`. After `)`, a member
    /// suffix is a word starting with `.` written directly against it.
    fn parse_postfix(&mut self) -> Result<Expr, SyntaxError> {
        let mut expr = self.parse_primary()?;
        let mut height = self.height;
        loop {
            if self.check(&TokenKind::LParen) {
                expr = self.parse_call_from(expr)?;
                height = height.max(self.height);
                continue;
            }
            let previous = &self.tokens[self.pos.saturating_sub(1)];
            let next = &self.tokens[self.pos.min(self.last_index())];
            let TokenKind::BareWord(word) = &next.kind else { break };
            let Some(fields) = word.strip_prefix('.') else { break };
            if previous.kind != TokenKind::RParen || previous.span.end != next.span.start {
                break;
            }
            if fields.is_empty() || fields.split('.').any(str::is_empty) {
                return Err(SyntaxError::UnexpectedToken {
                    expected: "a member name after `.`".into(),
                    found: word.clone(),
                    span: next.span,
                });
            }
            let span = next.span;
            for field in fields.split('.') {
                let joined = expr.span.join(span);
                expr = Expr::new(ExprKind::Member(Box::new(expr), field.to_string(), span), joined);
            }
            self.bump();
        }
        self.height = height;
        Ok(expr)
    }

    /// Parses `( args )` after `callee`. Leaves in `height` the levels the
    /// argument list uses (one for the list itself plus its deepest
    /// argument), not counting the callee.
    fn parse_call_from(&mut self, callee: Expr) -> Result<Expr, SyntaxError> {
        let open = self.expect(TokenKind::LParen, "`(`")?;
        self.enter(open.span)?;
        let mut args = Vec::new();
        let mut height = 0;
        if !self.check(&TokenKind::RParen) {
            loop {
                args.push(self.parse_value()?);
                height = height.max(self.height);
                if self.check(&TokenKind::Comma) {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        let close = self.expect(TokenKind::RParen, "`)` to close the argument list")?;
        self.leave();
        self.height = height + 1;
        let span = callee.span.join(close.span);
        Ok(Expr::new(ExprKind::Call(Box::new(callee), args), span))
    }

    fn parse_primary(&mut self) -> Result<Expr, SyntaxError> {
        let tok = self.peek().clone();
        self.height = 0;
        match &tok.kind {
            TokenKind::Int(n) => {
                self.bump();
                Ok(Expr::new(ExprKind::Int(*n), tok.span))
            }
            TokenKind::Float(n) => {
                self.bump();
                Ok(Expr::new(ExprKind::Float(*n), tok.span))
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr::new(ExprKind::Bool(true), tok.span))
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr::new(ExprKind::Bool(false), tok.span))
            }
            TokenKind::Nil => {
                self.bump();
                Ok(Expr::new(ExprKind::Nil, tok.span))
            }
            TokenKind::ColorLit(hex) => {
                self.bump();
                Ok(Expr::new(ExprKind::Color(hex.clone()), tok.span))
            }
            TokenKind::DurationLit(n, u) => {
                let (n, u) = (*n, u.clone());
                self.bump();
                Ok(Expr::new(ExprKind::Duration(n, u), tok.span))
            }
            TokenKind::QuotedString(s) => {
                let s = s.clone();
                self.bump();
                Ok(Expr::new(ExprKind::Str(StrLit::Quoted(s)), tok.span))
            }
            TokenKind::LBracket => self.parse_list(),
            TokenKind::LParen => {
                self.bump();
                self.enter(tok.span)?;
                let inner = self.parse_expr_bp(0)?;
                self.expect(TokenKind::RParen, "`)` to close the parenthesized expression")?;
                self.leave();
                self.height += 1;
                Ok(inner)
            }
            TokenKind::At => {
                self.bump();
                let (name, _) = self.expect_name("a variable name")?;
                Err(SyntaxError::AtInExpression { name, span: tok.span })
            }
            TokenKind::BareWord(w) => {
                let expr = classify_bare_word(w, tok.span, true)?;
                self.bump();
                Ok(expr)
            }
            TokenKind::Eof => Err(SyntaxError::UnexpectedEof { context: "an expression".into(), span: tok.span }),
            other => {
                Err(SyntaxError::UnexpectedToken { expected: "an expression".into(), found: other.describe(), span: tok.span })
            }
        }
    }
}

/// Classifies a bare-word token into an expression: `$`-containing words
/// interpolate into a string; a word with a dot splits into a member
/// access (`primary.darken` -> `Member(Ident("primary"), "darken")` --
/// whether `primary` is a real binding or this should fall back to the
/// literal string `"primary.darken"` is decided at evaluation time, not
/// here, since the parser can't know what's in scope); anything else is
/// a plain identifier, resolved at evaluation time as a known
/// variable/parameter/loop-var or, failing that, a literal string.
///
/// `in_expression` controls what a *pure* `$name` token (nothing else in
/// the word) does: inside a real expression that's the documented error
/// (`$name` cannot be used in an expression); in a single-token value
/// position it's valid interpolation, same as `$name` mixed with other
/// text (`$mod+Return`) always is.
fn classify_bare_word(word: &str, span: Span, in_expression: bool) -> Result<Expr, SyntaxError> {
    if let Some(name) = word.strip_prefix('$') {
        if in_expression && interp_name_len(name) == name.len() && !name.is_empty() {
            return Err(SyntaxError::DollarInExpression { name: name.to_string(), span });
        }
    }
    if word.contains('$') {
        return Ok(Expr::new(ExprKind::Str(parse_interpolated(word, span)), span));
    }
    if let Some((base, field)) = word.split_once('.') {
        let base_expr = Expr::new(ExprKind::Ident(base.to_string()), span);
        return Ok(Expr::new(ExprKind::Member(Box::new(base_expr), field.to_string(), span), span));
    }
    Ok(Expr::new(ExprKind::Ident(word.to_string()), span))
}

/// The byte length of the `ident` at the start of `text` (spec section 1):
/// a letter or `_`, then letters, digits, `_` and `-`. `0` if none.
fn interp_name_len(text: &str) -> usize {
    let mut chars = text.char_indices();
    match chars.next() {
        Some((_, c)) if c.is_alphabetic() || c == '_' => {}
        _ => return 0,
    }
    chars.find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == '-')).map_or(text.len(), |(i, _)| i)
}

/// Splits a bare word's text into literal and `$name` interpolation
/// parts. Each `$` starts the longest `ident` run after it, so `$a-b`
/// names `a-b` and `$mod+Return` names `mod`; anything else is literal
/// text, copied through unchanged.
fn parse_interpolated(text: &str, base_span: Span) -> StrLit {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let bytes_base = base_span.start;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '$' {
            let rest = &text[i + 1..];
            let name_len = interp_name_len(rest);
            if name_len == 0 {
                lit.push('$');
                continue;
            }
            if !lit.is_empty() {
                parts.push(StrPart::Lit(std::mem::take(&mut lit)));
            }
            let name = &rest[..name_len];
            let start = bytes_base + i as u32 + 1;
            let span = Span::new(start, start + name_len as u32);
            parts.push(StrPart::Interp(name.to_string(), span));
            // `name_len` is measured in bytes because it slices `rest`,
            // while `chars` advances Unicode scalar values. Advancing by
            // the byte length would skip punctuation/text after a name
            // containing non-ASCII characters.
            for _ in 0..name.chars().count() {
                chars.next();
            }
        } else {
            lit.push(c);
        }
    }
    if !lit.is_empty() || parts.is_empty() {
        parts.push(StrPart::Lit(lit));
    }
    StrLit::Bare(parts)
}
