//! メインウィンドウのメニューバー。
//!
//! 常に表示するバーは、ゲームの画像のすぐ上に、別の画像として付ける。
//! マウスを近づけたときだけ出すバーは、ウィンドウの大きさが変わらないように、ゲームの画像に重ねる。

use std::cell::{Cell, RefCell};

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Result, Value};

use super::Window;
use crate::{
    engine::engine,
    menu::{Bar, Entry, Look, Start, track},
    platform::{Display, Frame, Picture, WindowChange},
};

/// KAG のウィンドウが、メニューバーを一時的に表示している間だけ真にするメンバー。
const TEMPORARY_FLAG: &str = "trackTempMenuShowing";

struct Shown {
    entries: Vec<Entry>,
    bar: Bar,
    picture: Bitmap,
    screen: (i32, i32),
    display: Display,
    /// ゲームの画像に重ねる、一時的なもの。
    is_temporary: bool,
}

impl Shown {
    /// 入力の位置が、バーの上のどこか。
    fn place(&self, position: (i32, i32)) -> (i32, i32) {
        let (x, y) = self.display.position(position);
        // 重ねたバーでは、画面からはみ出した部分を、画面の上端とみなす。
        (x, if self.is_temporary { y.max(0) } else { y })
    }
}

#[derive(Default)]
pub struct MenuBar {
    /// スクリプトがメニューを変えた。
    is_changed: Cell<bool>,
    /// スクリプトがメニューを変えた回数。
    revision: Cell<u64>,
    shown: RefCell<Option<Shown>>,
    hovered: Cell<Option<usize>>,
    /// 指でメニューを呼び出せることを、ウィンドウの側に伝えたかどうか。
    is_offered: Cell<bool>,
}

fn entries(window: &Window, is_deep: bool) -> Result<Vec<Entry>> {
    match window.menu() {
        Some(menu) => Entry::list(&menu.call("_describe", &[is_deep.into()])?),
        None => Ok(Vec::new()),
    }
}

impl MenuBar {
    pub fn mark_changed(&self) {
        self.is_changed.set(true);
        self.revision.set(self.revision.get() + 1);
    }

    pub fn revision(&self) -> u64 {
        self.revision.get()
    }

    /// メニューや画面の大きさが変わっていれば作り直す。見た目が変わったら真を返す。
    pub fn update(&self, window: &Window, screen: (i32, i32)) -> Result<bool> {
        let platform = &engine().platform;
        let display = platform.display();
        let is_resized = self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| (shown.screen, shown.display) != (screen, display));
        if !self.is_changed.take() && !is_resized {
            return Ok(false);
        }
        let entries = entries(window, false)?;
        let is_touch = platform.is_touch_screen();
        let is_offered = is_touch && !entries.is_empty();
        if self.is_offered.replace(is_offered) != is_offered {
            platform.change_window(WindowChange::OffersMenu(is_offered));
        }
        let is_visible = match window.menu() {
            Some(menu) => menu.get("visible")?.truthy(),
            None => false,
        };
        if !is_visible || entries.is_empty() {
            return Ok(self.shown.take().is_some());
        }
        let is_temporary = window.flag_of_script(TEMPORARY_FLAG);
        let is_same = self.shown.borrow().as_ref().is_some_and(|shown| {
            let pairs = shown.entries.iter().zip(&entries);
            let is_same_place = shown.is_temporary == is_temporary;
            is_same_place
                && shown.entries.len() == entries.len()
                && pairs.into_iter().all(|(old, new)| old.looks_same(new))
        });
        if is_same && !is_resized {
            return Ok(false);
        }
        let bar = Bar::new(
            &entries,
            display.visible_size(screen).0,
            &Look::for_display(display, screen.1, is_touch),
        );
        let bar = if is_temporary { bar.inside() } else { bar };
        self.hovered.take();
        self.shown.replace(Some(Shown {
            picture: bar.picture(&entries, None),
            entries,
            bar,
            screen,
            display,
            is_temporary,
        }));
        Ok(true)
    }

    /// ゲームの画像に、表示中のバーを付けたもの。
    pub fn attach(&self, game: &Bitmap) -> Frame {
        let shown = self.shown.borrow();
        let picture = |is_temporary: bool| {
            let shown = shown.as_ref()?;
            (shown.is_temporary == is_temporary).then(|| Picture::from(&shown.picture))
        };
        Frame {
            game: game.into(),
            bar: picture(false),
            overlay: picture(true),
        }
    }

    /// ゲームの画像の上の位置が、バーの中かどうか。
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.shown.borrow().as_ref().is_some_and(|shown| {
            let (x, y) = shown.place((x, y));
            shown.bar.area.contains(x, y)
        })
    }

    pub fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let shown = self.shown.borrow();
        let shown = shown.as_ref()?;
        let (x, y) = shown.place((x, y));
        shown.bar.cell_at(x, y)
    }

    /// マウスが乗っている項目を変える。見た目が変わったら真を返す。
    pub fn hover(&self, item: Option<usize>) -> bool {
        if self.hovered.replace(item) == item {
            return false;
        }
        if let Some(shown) = &mut *self.shown.borrow_mut() {
            shown.picture = shown.bar.picture(&shown.entries, item);
        }
        true
    }

    /// `Alt` と一緒に押すと開く項目。
    pub fn find(&self, key: u16) -> Option<usize> {
        Entry::find(&self.shown.borrow().as_ref()?.entries, key)
    }

    /// 項目を選んでもらい、その処理をする。バーを表示していなければ、画面に重ねる。
    pub fn open(&self, window: &Window, index: Option<usize>) -> Result<()> {
        let entries = entries(window, true)?;
        let is_outside = window.is_main()
            && self
                .shown
                .borrow()
                .as_ref()
                .is_some_and(|shown| !shown.is_temporary);
        self.hover(None);
        window.tell_script("onEnterMenuLoop", &[])?;
        let chosen = track(&entries, Start::Bar { index, is_outside });
        window.tell_script("onExitMenuLoop", &[])?;
        match chosen.as_ref().and_then(Value::as_object) {
            Some(item) => item.call("_choose", &[]).map(drop),
            None => Ok(()),
        }
    }
}
