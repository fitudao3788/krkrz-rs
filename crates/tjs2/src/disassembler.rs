//! 不具合を調べるための、命令列の表示。

use std::fmt::Write;

use crate::{
    Object, Value,
    code::{Code, CodeKind},
    opcode::*,
};

/// 命令の長さと、`data` を指す引数の番号。
fn shape(code: &[i32]) -> (usize, &'static [usize]) {
    let length = match code[0] {
        CONST => return (3, &[2]),
        NOP | NF | RET | EXTRY | REGMEMBER | DEBUGGER => 1,
        CL | TT | TF | SETF | SETNF | LNOT | JF | JNF | JMP | INC | INCP | DEC | DECP | BNOT | TYPEOF
        | EVAL | EEXP | ASC | CHR | NUM | CHS | INV | CHKINV | INT | REAL | STR | OCTET | SRV | THROW
        | GLOBAL => 2,
        INCPD | DECPD => return (4, &[3]),
        INCPI | DECPI => 4,
        TYPEOFD | GPD | GPDS | DELD => return (4, &[3]),
        TYPEOFI | GPI | GPIS | DELI | SPI | SPIE | SPIS => 4,
        SPD | SPDE | SPDEH | SPDS => return (4, &[2]),
        CALL | NEW => 4 + arguments(code[3]),
        CALLD => return (5 + arguments(code[4]), &[3]),
        CALLI => 5 + arguments(code[4]),
        code if (LOR..BNOT).contains(&code) => match (code - LOR) % 4 {
            1 => return (5, &[3]),
            2 => 5,
            _ => 3,
        },
        _ => 3,
    };
    (length, &[])
}

fn arguments(count: i32) -> usize {
    match count {
        -1 => 0,
        // 展開する引数があるときは、種類と番号の組が続く。
        -2 => 0,
        count => count as usize,
    }
}

fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => format!("{:?}", text.to_string()),
        Value::Object(Some(object), _) => match object.code() {
            Some(code) => format!("<{:?} {}>", code.kind, code.name),
            None => "<object>".into(),
        },
        value => value.to_display(),
    }
}

fn write_code(output: &mut String, code: &Code) {
    let mut at = 0;
    while at < code.code.len() {
        let rest = &code.code[at..];
        let (mut length, data) = shape(rest);
        let count_at = if matches!(rest[0], CALL | NEW) { 3 } else { 4 };
        if matches!(rest[0], CALL | NEW | CALLD | CALLI) && rest.get(count_at) == Some(&-2) {
            length = count_at + 2 + rest[count_at + 1] as usize * 2;
        }
        let name = NAMES.get(rest[0] as usize).copied().unwrap_or("?");
        let _ = write!(output, "  {at:4} {name}");
        for (index, operand) in rest.iter().enumerate().take(length).skip(1) {
            if data.contains(&index) {
                let _ = write!(
                    output,
                    " {}",
                    code.data.get(*operand as usize).map_or("?".into(), describe)
                );
            } else {
                let _ = write!(output, " {operand}");
            }
        }
        output.push('\n');
        at += length;
    }
}

fn visit(object: &Object, name: &str, output: &mut String, seen: &mut Vec<Object>) {
    let Some(code) = object.code() else { return };
    if seen.contains(object) {
        return;
    }
    seen.push(object.clone());
    if name == "*" || code.name.eq_str(name) || (name.is_empty() && code.kind == CodeKind::TopLevel) {
        let class = code
            .class_name
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        let _ = writeln!(
            output,
            "{:?} {class}.{} (引数 {})",
            code.kind, code.name, code.args
        );
        write_code(output, code);
        for (member, _) in object.members() {
            let _ = writeln!(output, "  メンバー {member}");
        }
    }
    let nested = [&code.setter, &code.getter, &code.super_getter];
    let nested = nested.into_iter().filter_map(|slot| slot.borrow().clone());
    let constants = code.data.iter().filter_map(Value::as_object).cloned();
    let members = object
        .members()
        .into_iter()
        .filter_map(|(_, value)| value.as_object().cloned());
    for object in nested.chain(constants).chain(members).collect::<Vec<_>>() {
        visit(&object, name, output, seen);
    }
}

/// `program` に含まれる、名前が `name` の関数を表示する。空なら最上位の処理、`*` ならすべて。
pub fn disassemble(program: &Object, name: &str) -> String {
    let mut output = String::new();
    visit(program, name, &mut output, &mut Vec::new());
    output
}
