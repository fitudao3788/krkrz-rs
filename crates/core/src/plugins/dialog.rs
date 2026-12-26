//! `win32dialog.dll` のダイアログ。クラスの形はスクリプトで作り、部品の表示と操作を受け持つ。

use std::{cell::RefCell, rc::Rc};

use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

use super::run_script;
use crate::{
    dialog::{self, Control, Dialog},
    engine::engine,
    text_box::{self, Request},
};

/// 開いているダイアログの部品。
struct Controls(Rc<RefCell<Dialog>>);

impl Native for Controls {}

fn this(call: &Call) -> Result<Rc<Controls>> {
    call.native()
}

/// 引数の番号の部品を扱う。なければ void を返す。
fn with_control(call: &Call, operation: impl FnOnce(&mut Control) -> Result<Value>) -> Result<Value> {
    let this = this(call)?;
    let mut dialog = this.0.borrow_mut();
    dialog.find(call.get(0)?).map_or(Ok(Value::Void), operation)
}

/// `(表題, 幅, 高さ, 文字のポイント数, 部品の配列)`
fn construct(call: &Call) -> Result<Value> {
    call.require(5)?;
    let items = call.arg(4).object()?.items();
    let items = items.ok_or_else(|| Error::message("ダイアログの部品が配列ではありません"))?;
    let controls = items.borrow().iter().map(Control::read).collect::<Result<_>>()?;
    let title: String = call.get(0)?;
    let dialog = Dialog::new(&title, (call.get(1)?, call.get(2)?), call.get(3)?, controls);
    this(call)?.0.replace(dialog);
    Ok(Value::Void)
}

/// 起きたことを、スクリプトの `__receive` の引数の配列で返す。終了するときや、`wake` されたときは void。
fn wait(call: &Call) -> Result<Value> {
    let event = dialog::wait(&this(call)?.0);
    Ok(event.map_or(Value::Void, |event| {
        Object::array(event.to_arguments().into()).into()
    }))
}

fn ask_text(call: &Call) -> Result<Value> {
    call.require(4)?;
    let (caption, prompt, initial) = (
        call.get::<String>(0)?,
        call.get::<String>(1)?,
        call.get::<String>(2)?,
    );
    let request = Request {
        caption: &caption,
        prompt: &prompt,
        initial: &initial,
        is_multiline: call.get(3)?,
    };
    Ok(text_box::ask(request).map_or(Value::Void, |text| text.as_str().into()))
}

pub fn register(global: &Object) -> Result<()> {
    run_script(include_str!("../scripts/win32_dialog.tjs"), "win32_dialog.tjs")?;
    ClassBuilder::extend(global, "WIN32Dialog")
        .static_method("askText", ask_text)
        .static_method("askMessage", |call| {
            call.require(3)?;
            let [text, caption] = [call.get::<String>(1)?, call.get(2)?];
            Ok(dialog::ask_message(call.get(0)?, &text, &caption).into())
        });
    ClassBuilder::new("WIN32Dialog__Controls", |object| {
        let empty = Dialog::new("", (0, 0), 0, Vec::new());
        object.attach(Rc::new(Controls(Rc::new(RefCell::new(empty)))));
    })
    .constructor(construct)
    .method("wait", wait)
    .method("wake", |call| {
        this(call)?.0.borrow_mut().wake();
        Ok(Value::Void)
    })
    .method("finish", |_| {
        dialog::finish();
        Ok(Value::Void)
    })
    // 引数は、起きたことを受け取るダイアログと、ゲームを操作できなくするかどうか。
    .method("float", |call| {
        let dialog = &this(call)?.0;
        engine()
            .dialogs
            .open(dialog, call.arg(0).object()?, call.get_or(1, false)?);
        Ok(Value::Void)
    })
    .method("hide", |call| {
        engine().dialogs.close(&this(call)?.0);
        Ok(Value::Void)
    })
    .method("pump", |_| {
        engine().dialogs.pump();
        Ok(Value::Void)
    })
    .method("send", |call| {
        call.require(4)?;
        let (message, first) = (call.get(1)?, call.arg(2).int()?);
        with_control(call, |control| {
            Ok(control.receive(message, first, call.arg(3))?.into())
        })
    })
    .method("getText", |call| {
        with_control(call, |control| Ok(control.text.as_str().into()))
    })
    .method("setText", |call| {
        with_control(call, |control| {
            control.text = call.get(1)?;
            Ok(Value::Void)
        })
    })
    .method("isEnabled", |call| {
        with_control(call, |control| Ok(control.is_enabled.into()))
    })
    .method("setEnabled", |call| {
        with_control(call, |control| {
            control.is_enabled = call.get(1)?;
            Ok(Value::Void)
        })
    })
    .method("focus", |call| {
        this(call)?.0.borrow_mut().focus(call.get(0)?);
        Ok(Value::Void)
    })
    .register(global);
    Ok(())
}
