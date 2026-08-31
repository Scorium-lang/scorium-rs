use scorium_core::ast::{BinOp, Document, Expr, ExprKind, HeaderValue, Item, ItemKind, StrLit, StrPart, UnOp};
use scorium_core::SCORIUM_LANGUAGE_VERSION;
use serde_json::{json, Value};

pub fn document(document: &Document) -> Value {
    json!({
        "type": "document",
        "language_version": SCORIUM_LANGUAGE_VERSION,
        "items": document.items.iter().map(item).collect::<Vec<_>>(),
    })
}

fn items(values: &[Item]) -> Vec<Value> {
    values.iter().map(item).collect()
}

fn item(value: &Item) -> Value {
    match &value.kind {
        ItemKind::Leaf(leaf) => json!({ "kind": "leaf", "key": leaf.key, "value": expr(&leaf.value) }),
        ItemKind::Node(node) => {
            let header = node.header.as_ref().map(|header| match header {
                HeaderValue::Bare(text) => json!({ "kind": "bare", "text": text }),
                HeaderValue::Quoted(text) => json!({ "kind": "quoted", "text": text }),
            });
            json!({ "kind": "node", "name": node.name, "header": header, "body": items(&node.body) })
        }
        ItemKind::VarDef(var) => json!({ "kind": "var", "name": var.name, "value": expr(&var.value) }),
        ItemKind::Include(include) => json!({
            "kind": "include",
            "path": { "kind": "string", "value": string(&include.path) },
        }),
        ItemKind::If(statement) => json!({
            "kind": "if",
            "condition": expr(&statement.cond),
            "then": items(&statement.then_body),
            "else_if": statement.elifs.iter().map(|(condition, body)| {
                json!({ "condition": expr(condition), "body": items(body) })
            }).collect::<Vec<_>>(),
            "else": statement.else_body.as_ref().map(|body| items(body)),
        }),
        ItemKind::For(statement) => json!({
            "kind": "for",
            "variable": statement.var,
            "start": expr(&statement.start),
            "stop": expr(&statement.stop),
            "step": statement.step.as_ref().map(expr),
            "body": items(&statement.body),
        }),
        ItemKind::While(statement) => json!({
            "kind": "while", "condition": expr(&statement.cond), "body": items(&statement.body),
        }),
        ItemKind::Local(local) => json!({ "kind": "local", "name": local.name, "value": expr(&local.value) }),
        ItemKind::Return(ret) => json!({ "kind": "return", "value": ret.value.as_ref().map(expr) }),
        ItemKind::FnDef(function) => json!({
            "kind": "function", "name": function.name, "parameters": function.params, "body": items(&function.body),
        }),
        ItemKind::Call(call) => json!({ "kind": "call", "expression": expr(call) }),
        ItemKind::Script(script) => json!({ "kind": "script", "raw": script.raw }),
    }
}

fn string(value: &StrLit) -> Value {
    match value {
        StrLit::Quoted(text) => json!({ "kind": "quoted", "text": text }),
        StrLit::Bare(parts) => json!({
            "kind": "bare",
            "parts": parts.iter().map(|part| match part {
                StrPart::Lit(text) => json!({ "kind": "literal", "text": text }),
                StrPart::Interp(name, _) => json!({ "kind": "interpolation", "name": name }),
            }).collect::<Vec<_>>(),
        }),
    }
}

fn expr(value: &Expr) -> Value {
    match &value.kind {
        ExprKind::Int(number) => json!({ "kind": "int", "value": number.to_string() }),
        ExprKind::Float(number) => json!({ "kind": "float", "value": float(*number) }),
        ExprKind::Bool(boolean) => json!({ "kind": "bool", "value": boolean }),
        ExprKind::Nil => json!({ "kind": "nil" }),
        ExprKind::Str(value) => json!({ "kind": "string", "value": string(value) }),
        ExprKind::Color(value) => json!({ "kind": "color", "value": value.to_uppercase() }),
        ExprKind::Duration(amount, unit) => json!({ "kind": "duration", "amount": float(*amount), "unit": unit }),
        ExprKind::List(values) => json!({ "kind": "list", "items": values.iter().map(expr).collect::<Vec<_>>() }),
        ExprKind::Ident(name) => json!({ "kind": "identifier", "name": name }),
        ExprKind::Unary(operator, operand) => json!({
            "kind": "unary", "operator": unary(*operator), "operand": expr(operand),
        }),
        ExprKind::Binary(operator, left, right) => json!({
            "kind": "binary", "operator": binary(*operator), "left": expr(left), "right": expr(right),
        }),
        ExprKind::Call(callee, arguments) => json!({
            "kind": "invoke", "callee": expr(callee), "arguments": arguments.iter().map(expr).collect::<Vec<_>>(),
        }),
        ExprKind::Member(base, field, _) => json!({ "kind": "member", "base": expr(base), "field": field }),
    }
}

fn float(value: f64) -> String {
    if value.is_nan() {
        "nan".into()
    } else if value == f64::INFINITY {
        "inf".into()
    } else if value == f64::NEG_INFINITY {
        "-inf".into()
    } else {
        value.to_string()
    }
}

fn unary(operator: UnOp) -> &'static str {
    match operator {
        UnOp::Neg => "neg",
        UnOp::Not => "not",
    }
}

fn binary(operator: BinOp) -> &'static str {
    match operator {
        BinOp::Add => "add",
        BinOp::Sub => "sub",
        BinOp::Mul => "mul",
        BinOp::Div => "div",
        BinOp::Mod => "mod",
        BinOp::Eq => "eq",
        BinOp::NotEq => "noteq",
        BinOp::Lt => "lt",
        BinOp::Gt => "gt",
        BinOp::LtEq => "lte",
        BinOp::GtEq => "gte",
        BinOp::And => "and",
        BinOp::Or => "or",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scorium_core::{parse, Source};

    #[test]
    fn stable_numeric_and_header_shapes() {
        let source = Source::new("test.scor", "server \"primary\" {\n port = 8000 + 80\n}\n");
        let parsed = parse(&source).unwrap();
        let value = document(&parsed);
        assert_eq!(value["type"], "document");
        assert_eq!(value["language_version"], "0.2.1");
        assert_eq!(value["items"][0]["header"]["kind"], "quoted");
        assert_eq!(value["items"][0]["body"][0]["value"]["operator"], "add");
    }
}
