use miette::Diagnostic;
use scorium_core::ast::{ExprKind, ItemKind, StrLit, StrPart};
use scorium_core::{parse, Source};

fn parse_ok(src: &str) -> scorium_core::Document {
    let source = Source::new("<test>", src);
    match scorium_core::parse(&source) {
        Ok(doc) => doc,
        Err(e) => panic!("expected {src:?} to parse, got: {e}"),
    }
}

fn parse_err(src: &str) -> scorium_core::SyntaxError {
    let source = Source::new("<test>", src);
    scorium_core::parse(&source).expect_err("expected a parse error")
}

#[test]
fn basic_node_and_leaves() {
    let doc = parse_ok(
        r#"
        server {
            port = 8080
            timeout = 5s
            enabled = true
        }
        "#,
    );
    assert_eq!(doc.items.len(), 1);
    let ItemKind::Node(node) = &doc.items[0].kind else { panic!("expected node") };
    assert_eq!(node.name, "server");
    assert_eq!(node.body.len(), 3);
}

#[test]
fn nested_nodes() {
    let doc = parse_ok(
        r#"
        server {
            tls {
                enabled = true
                certificate = cert.pem
            }
        }
        "#,
    );
    let ItemKind::Node(server) = &doc.items[0].kind else { panic!() };
    let ItemKind::Node(tls) = &server.body[0].kind else { panic!() };
    assert_eq!(tls.name, "tls");
    let ItemKind::Leaf(cert) = &tls.body[1].kind else { panic!() };
    assert_eq!(cert.key, "certificate");
    // `cert.pem` has a dot, so it parses as member access on `cert`; since
    // `cert` isn't a defined variable, evaluation falls back to the
    // literal string "cert.pem" (see scorium-lua's eval tests).
    match &cert.value.kind {
        ExprKind::Member(base, field, _) => {
            assert!(matches!(&base.kind, ExprKind::Ident(n) if n == "cert"));
            assert_eq!(field, "pem");
        }
        other => panic!("expected member access, got {other:?}"),
    }
}

#[test]
fn typed_leaves() {
    let doc = parse_ok(
        r#"
        leaf_int = 8080
        leaf_bool = true
        leaf_bare = zsh
        leaf_quoted = "$HOME/example"
        leaf_color = #8EDDFF
        leaf_duration = 600ms
        leaf_list = [one, two, "three four"]
        "#,
    );
    assert_eq!(doc.items.len(), 7);
    let get = |i: usize| -> &scorium_core::ast::LeafDecl {
        let ItemKind::Leaf(l) = &doc.items[i].kind else { panic!() };
        l
    };
    assert!(matches!(get(0).value.kind, ExprKind::Int(8080)));
    assert!(matches!(get(1).value.kind, ExprKind::Bool(true)));
    assert!(matches!(&get(3).value.kind, ExprKind::Str(StrLit::Quoted(s)) if s == "$HOME/example"));
    assert!(matches!(&get(4).value.kind, ExprKind::Color(hex) if hex == "8EDDFF"));
    assert!(matches!(get(5).value.kind, ExprKind::Duration(600.0, _)));
    let ExprKind::List(items) = &get(6).value.kind else { panic!() };
    assert_eq!(items.len(), 3);
}

#[test]
fn quoted_strings_are_never_interpolated() {
    let doc = parse_ok(r#"path = "$HOME/example""#);
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    assert!(matches!(&leaf.value.kind, ExprKind::Str(StrLit::Quoted(s)) if s == "$HOME/example"));
}

#[test]
fn invalid_quoted_string_escape_is_rejected() {
    let source = Source::new("<test>", r#"value = "bad\q""#);
    let error = parse(&source).expect_err("invalid escape must fail");
    assert_eq!(error.code().expect("diagnostic code").to_string(), "scorium::lex::unexpected_char");
}

#[test]
fn bare_string_interpolation_parts() {
    let doc = parse_ok("binding = $mod+Return");
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    let ExprKind::Str(StrLit::Bare(parts)) = &leaf.value.kind else { panic!("expected bare string") };
    assert_eq!(parts.len(), 2);
    assert!(matches!(&parts[0], StrPart::Interp(name, _) if name == "mod"));
    assert!(matches!(&parts[1], StrPart::Lit(s) if s == "+Return"));
}

#[test]
fn unicode_interpolation_does_not_consume_following_text() {
    // `-` is part of an interpolated name, so `+` ends it here.
    let doc = parse_ok("binding = $café+x");
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    let ExprKind::Str(StrLit::Bare(parts)) = &leaf.value.kind else { panic!() };
    assert!(matches!(&parts[0], StrPart::Interp(name, _) if name == "café"));
    assert!(matches!(&parts[1], StrPart::Lit(text) if text == "+x"));
}

#[test]
fn variable_definition() {
    let doc = parse_ok("@mod = SUPER");
    let ItemKind::VarDef(v) = &doc.items[0].kind else { panic!() };
    assert_eq!(v.name, "mod");
}

#[test]
fn expression_arithmetic() {
    let doc = parse_ok("size = base * 2");
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    let ExprKind::Binary(op, lhs, rhs) = &leaf.value.kind else { panic!("expected binary expr") };
    assert_eq!(*op, scorium_core::ast::BinOp::Mul);
    assert!(matches!(&lhs.kind, ExprKind::Ident(n) if n == "base"));
    assert!(matches!(rhs.kind, ExprKind::Int(2)));
}

#[test]
fn squeezed_multiply_is_an_error() {
    let err = parse_err("size = base*2");
    assert!(matches!(err, scorium_core::SyntaxError::SqueezedOperator { .. }), "got: {err:?}");
}

#[test]
fn unspaced_plus_is_a_bare_string() {
    // SUPER+Return must NOT error: `+`/`-` stay embeddable unspaced. It
    // parses as a plain identifier (no `$`, no `.`), which falls back to
    // the literal string "SUPER+Return" at evaluation time since it's
    // never a defined variable.
    let doc = parse_ok("key = SUPER+Return");
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    assert!(matches!(&leaf.value.kind, ExprKind::Ident(n) if n == "SUPER+Return"));
}

#[test]
fn dollar_in_expression_errors() {
    let err = parse_err("gaps = $base * 2");
    assert!(matches!(err, scorium_core::SyntaxError::DollarInExpression { .. }), "got: {err:?}");
}

#[test]
fn at_in_expression_errors() {
    let err = parse_err("gaps = @base * 2");
    assert!(matches!(err, scorium_core::SyntaxError::AtInExpression { .. }), "got: {err:?}");
}

#[test]
fn condition_bare_word_is_ident_not_string() {
    let doc = parse_ok("if debug then\n    x = 1\nend");
    let ItemKind::If(stmt) = &doc.items[0].kind else { panic!() };
    assert!(matches!(&stmt.cond.kind, ExprKind::Ident(n) if n == "debug"));
}

#[test]
fn if_elseif_else() {
    let doc = parse_ok(
        r#"
        if environment == production then
            server {
                workers = 8
            }
        elseif environment == staging then
            server {
                workers = 4
            }
        else
            server {
                workers = 2
            }
        end
        "#,
    );
    let ItemKind::If(stmt) = &doc.items[0].kind else { panic!() };
    assert_eq!(stmt.elifs.len(), 1);
    assert!(stmt.else_body.is_some());
}

#[test]
fn for_loop() {
    let doc = parse_ok(
        r#"
        for i = 1, 3 do
            server {
                port = base_port + i
                name = node-$i
            }
        end
        "#,
    );
    let ItemKind::For(stmt) = &doc.items[0].kind else { panic!() };
    assert_eq!(stmt.var, "i");
    assert!(matches!(stmt.start.kind, ExprKind::Int(1)));
    assert!(matches!(stmt.stop.kind, ExprKind::Int(3)));
}

#[test]
fn function_definition() {
    let doc = parse_ok(
        r#"
        fn service(name, port) {
            service {
                id = $name
                port = port
            }
        }
        "#,
    );
    let ItemKind::FnDef(f) = &doc.items[0].kind else { panic!() };
    assert_eq!(f.name, "service");
    assert_eq!(f.params, vec!["name".to_string(), "port".to_string()]);
}

#[test]
fn call_statement() {
    let doc = parse_ok("service(web, 8080)");
    assert!(matches!(&doc.items[0].kind, ItemKind::Call(_)));
}

#[test]
fn include_statement() {
    let doc = parse_ok(r#"include "theme.scor""#);
    let ItemKind::Include(inc) = &doc.items[0].kind else { panic!() };
    assert!(matches!(&inc.path, StrLit::Quoted(s) if s == "theme.scor"));
}

#[test]
fn script_block_raw_capture() {
    let doc = parse_ok(
        r#"
        script {
            local x = 1 + 1
        }
        "#,
    );
    let ItemKind::Script(s) = &doc.items[0].kind else { panic!() };
    assert!(s.raw.contains("local x = 1 + 1"));
}

#[test]
fn script_block_with_braces_and_lua_strings() {
    let doc = parse_ok(
        r#"
        script {
            local t = { a = 1, b = 'x{y}z' }
        }
        "#,
    );
    let ItemKind::Script(s) = &doc.items[0].kind else { panic!() };
    assert!(s.raw.contains("x{y}z"));
}

#[test]
fn script_body_supports_compact_lua_and_long_brackets() {
    let doc = parse_ok(
        r#"script { local ratio=a/b; local text=[==[ } still text ]==]; --[=[ } still comment ]=]
return {value=ratio} }"#,
    );
    let ItemKind::Script(s) = &doc.items[0].kind else { panic!() };
    assert!(s.raw.contains("ratio=a/b"));
    assert!(s.raw.contains("[==[ } still text ]==]"));
    assert!(s.raw.contains("--[=[ } still comment ]=]"));
    assert!(s.raw.contains("return {value=ratio}"));
}

#[test]
fn comments_are_preserved_as_trivia() {
    let doc = parse_ok("# leading comment\nport = 8080 # trailing comment\n-- lua style\n--[[ block ]]\ntimeout = 5s");
    assert_eq!(doc.items.len(), 2);
    assert_eq!(doc.items[0].trivia.leading.len(), 1);
    assert!(doc.items[0].trivia.trailing.is_some());
    assert_eq!(doc.items[1].trivia.leading.len(), 2);
}

#[test]
fn hash_comment_vs_color_literal() {
    let doc = parse_ok("primary = #8EDDFF\n# just a comment\ntimeout = 5s");
    assert_eq!(doc.items.len(), 2);
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    assert!(matches!(&leaf.value.kind, ExprKind::Color(_)));
}

#[test]
fn malformed_syntax_reports_span() {
    let err = parse_err("server {\n    port = \n}");
    assert!(matches!(err, scorium_core::SyntaxError::UnexpectedToken { .. }));
}

#[test]
fn node_header() {
    let doc = parse_ok(
        r#"
        output eDP-1 {
            enabled = true
        }
        "#,
    );
    let ItemKind::Node(node) = &doc.items[0].kind else { panic!() };
    assert_eq!(node.name, "output");
    assert!(node.header.is_some());
}

fn leaf_value(src: &str) -> ExprKind {
    let doc = parse_ok(src);
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!("expected a leaf in {src:?}") };
    leaf.value.kind.clone()
}

#[test]
fn single_quote_outside_a_script_is_an_unexpected_char() {
    let err = parse_err("x = 'hello'");
    assert_eq!(err.code().unwrap().to_string(), "scorium::lex::unexpected_char");
    // Inside a script body Lua's single-quoted strings are still fine.
    parse_ok("script {\n    local s = '}'\n}");
}

#[test]
fn squeezed_equality_is_an_error() {
    for src in ["x = 1==2", "x = a==b"] {
        let err = parse_err(src);
        assert_eq!(err.code().unwrap().to_string(), "scorium::lex::squeezed_operator", "{src}");
    }
    assert!(matches!(leaf_value("x = 1 == 2"), ExprKind::Binary(..)));
    // A single `=` is never squeezed.
    parse_ok("port=8080");
}

#[test]
fn integer_literals_outside_i64_are_lex_errors() {
    for src in ["x = 9223372036854775808", "x = [1, 99999999999999999999]", "x = -9223372036854775808"] {
        let err = parse_err(src);
        assert_eq!(err.code().unwrap().to_string(), "scorium::lex::integer_out_of_range", "{src}");
    }
    assert!(matches!(leaf_value("x = 9223372036854775807"), ExprKind::Int(i64::MAX)));
    // A duration amount is a float and is not range-checked.
    assert!(matches!(leaf_value("x = 10000000000000000000ms"), ExprKind::Duration(..)));
}

#[test]
fn number_words_follow_the_spec_classification() {
    assert!(matches!(leaf_value("x = .5"), ExprKind::Float(f) if f == 0.5));
    assert!(matches!(leaf_value("x = .5s"), ExprKind::Duration(f, ref u) if f == 0.5 && u == "s"));
    for word in ["5.", "5.s", "1.2.3s", "1e5", "1.5e3", "1h"] {
        // A bare word; dotted ones split into a member access that falls
        // back to the literal string at evaluation time.
        let value = leaf_value(&format!("x = {word}"));
        assert!(matches!(value, ExprKind::Ident(_) | ExprKind::Member(..)), "{word}: {value:?}");
    }
}

#[test]
fn hash_after_a_complete_value_is_a_comment() {
    let doc = parse_ok("x = 1 #ffffff\n#abcdef\ny = [#000000, #ffffffff]");
    assert_eq!(doc.items.len(), 2);
    let ItemKind::Leaf(leaf) = &doc.items[0].kind else { panic!() };
    assert!(matches!(leaf.value.kind, ExprKind::Int(1)));
    assert_eq!(doc.items[0].trivia.trailing.as_ref().unwrap().text, "ffffff");
    assert_eq!(doc.items[1].trivia.leading[0].text, "abcdef");
    let ItemKind::Leaf(leaf) = &doc.items[1].kind else { panic!() };
    let ExprKind::List(items) = &leaf.value.kind else { panic!() };
    assert!(items.iter().all(|item| matches!(item.kind, ExprKind::Color(_))));
}

#[test]
fn interpolated_names_include_dashes() {
    let ExprKind::Str(StrLit::Bare(parts)) = leaf_value("x = $a-b+c") else { panic!() };
    assert!(matches!(&parts[0], StrPart::Interp(name, _) if name == "a-b"));
    assert!(matches!(&parts[1], StrPart::Lit(text) if text == "+c"));
}

#[test]
fn only_one_item_per_line() {
    for src in ["a = 1 b = 2", "f() f()", "n { } x = 1"] {
        let err = parse_err(src);
        assert_eq!(err.code().unwrap().to_string(), "scorium::parse::unexpected_token", "{src}");
    }
    parse_ok(
        "n { x = 1 }
if ok then x = 1 end
x = 1 # comment",
    );
}

#[test]
fn bare_return_never_reads_the_next_line() {
    let doc = parse_ok(
        "fn f() { return }
fn g() {
    return
    y = 1
}
fn h() {
    return -- why
}",
    );
    for item in &doc.items {
        let ItemKind::FnDef(f) = &item.kind else { panic!() };
        let ItemKind::Return(r) = &f.body[0].kind else { panic!() };
        assert!(r.value.is_none());
    }
    let ItemKind::FnDef(g) = &doc.items[1].kind else { panic!() };
    assert_eq!(g.body.len(), 2);
}

#[test]
fn comparisons_do_not_chain() {
    for src in ["x = 1 < 2 < 3", "x = a == b == c", "x = 1 + 1 == 2 ~= false"] {
        let err = parse_err(src);
        assert_eq!(err.code().unwrap().to_string(), "scorium::parse::unexpected_token", "{src}");
    }
    parse_ok(
        "x = (1 < 2) == true
y = a == b and c == d",
    );
}

#[test]
fn postfix_chains_and_list_operands() {
    let ExprKind::Call(callee, _) = leaf_value("a = c.darken(0.5).lighten(0.5)") else { panic!() };
    assert!(matches!(&callee.kind, ExprKind::Member(_, field, _) if field == "lighten"));
    let ExprKind::Call(callee, _) = leaf_value("a = (c).darken(0.5)") else { panic!() };
    assert!(matches!(&callee.kind, ExprKind::Member(_, field, _) if field == "darken"));
    assert!(matches!(leaf_value("a = [1] ~= nil"), ExprKind::Binary(..)));
    assert!(matches!(leaf_value("a = [one, two]"), ExprKind::List(_)));
}

fn nesting_err(src: &str, limit: usize) -> bool {
    let source = Source::new("<test>", src);
    match scorium_core::parse_with_nesting_limit(&source, limit) {
        Ok(_) => false,
        Err(error) => {
            assert_eq!(error.code().unwrap().to_string(), "scorium::parse::nesting_too_deep", "{src}: {error}");
            true
        }
    }
}

/// Runs `f` on a thread with a main-thread-sized stack. A debug build
/// uses several KiB of stack per nesting level, more than the 2 MiB a
/// test thread gets at the default limit of 256.
fn with_main_thread_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(f).unwrap().join().unwrap();
}

#[test]
fn nesting_depth_is_limited() {
    with_main_thread_stack(check_nesting_depth);
}

fn check_nesting_depth() {
    assert!(!nesting_err("x = ((((((((1))))))))", 8));
    assert!(nesting_err("x = (((((((((1)))))))))", 8));
    assert!(nesting_err("x = [[[[[[[[[1]]]]]]]]]", 8));
    assert!(nesting_err("x = - - - - - - - - - 1", 8));
    assert!(!nesting_err("x = - - - - - - - - 1", 8));
    assert!(nesting_err("n {\n    if true then\n        x = [(- (1))]\n    end\n}", 5));
    // Binary operands count: `1 + 2 + 3` is two levels.
    assert!(!nesting_err("x = 1 + 2 + 3", 2));
    assert!(nesting_err("x = 1 + 2 + 3 + 4", 2));
    assert!(nesting_err("x = f(g(h(1)))", 2));
    let mut nodes = String::new();
    for i in 0..9 {
        nodes.push_str(&format!("n{i} {{\n"));
    }
    nodes.push_str(&"}\n".repeat(9));
    assert!(nesting_err(&nodes, 8));
    // Very deep input is a diagnostic, not a stack overflow.
    let deep = format!("x = {}1{}", "(".repeat(100_000), ")".repeat(100_000));
    assert!(nesting_err(&deep, 256));
    let deep = format!("x = {}1", "- ".repeat(100_000));
    assert!(nesting_err(&deep, 256));
}
