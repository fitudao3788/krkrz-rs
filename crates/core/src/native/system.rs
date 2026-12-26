//! `System` クラス。

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use crate::{
    dialog,
    engine::engine,
    platform::Question,
    registry::{self, Data},
    storage::{GAME_ROOT, USER_ROOT},
    text_box,
};

pub const VERSION: &str = "1.2.0.3";

fn screen(index: usize) -> Value {
    let (width, height) = engine().platform.screen_size();
    [width, height][index].into()
}

/// 色の名前の番号を実際の色に直す。Windows の既定の配色を使う。
fn actual_color(color: u32) -> u32 {
    const SYSTEM_COLORS: [u32; 25] = [
        0xc8c8c8, 0x000000, 0x99b4d1, 0xbfcddb, 0xf0f0f0, 0xffffff, 0x646464, 0x000000, 0x000000, 0x000000,
        0xb4b4b4, 0xf4f7fc, 0xababab, 0x0078d7, 0xffffff, 0xf0f0f0, 0xa0a0a0, 0x6d6d6d, 0x000000, 0x000000,
        0xffffff, 0x696969, 0xe3e3e3, 0x000000, 0xffffe1,
    ];
    if color & 0xff00_0000 != 0x8000_0000 {
        return color;
    }
    SYSTEM_COLORS.get((color & 0xff) as usize).copied().unwrap_or(0)
}

/// Windows の版。Windows でなければ、広く使われたものを名乗る。
pub fn os_build() -> i64 {
    const DEFAULT: i64 = 19045;
    const PLACE: &str = r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion\CurrentBuildNumber";
    match registry::read(PLACE) {
        Some(Data::Text(build)) => build.parse().unwrap_or(DEFAULT),
        _ => DEFAULT,
    }
}

fn terminate(_: &Call) -> Result<Value> {
    engine().terminate();
    Ok(Value::Void)
}

pub fn version_information() -> String {
    format!("krkrz-rs (吉里吉里Z {VERSION} 互換)")
}

/// `名前の配列, 読み込む量の上限, 時間の上限` の引数で、画像を前もって読み込む。
fn touch_images(call: &Call) -> Result<Value> {
    let names = call
        .arg(0)
        .as_object()
        .and_then(Object::items)
        .ok_or_else(|| Error::message("配列を指定してください"))?;
    let names = names
        .borrow()
        .iter()
        .map(|name| Ok(name.string()?.to_string()))
        .collect::<Result<Vec<_>>>()?;
    let engine = engine();
    let whole = usize::try_from(engine.images.limit()).unwrap_or(usize::MAX);
    // 負の値は、全体の量から引くことを表す。
    let limit = match call.get_or::<i64>(1, 0)? {
        0 => whole,
        limit if limit < 0 => whole.saturating_sub(limit.unsigned_abs() as usize),
        limit => limit as usize,
    };
    let timeout = call.get_or::<u64>(2, 0)?;
    engine.images.preload(
        &names,
        limit,
        (timeout > 0).then(|| engine.platform.now() + timeout),
    );
    Ok(Value::Void)
}

fn uuid() -> String {
    let mut bits = [0u8; 16];
    for half in bits.chunks_mut(8) {
        use std::hash::{BuildHasher, RandomState};
        half.copy_from_slice(&RandomState::new().hash_one(0).to_le_bytes());
    }
    bits[6] = bits[6] & 0x0f | 0x40;
    bits[8] = bits[8] & 0x3f | 0x80;
    let digits: String = bits.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &digits[..8],
        &digits[8..12],
        &digits[12..16],
        &digits[16..20],
        &digits[20..]
    )
}

pub fn register(global: &Object) {
    ClassBuilder::new("System", |_| {})
        .static_method("terminate", terminate)
        .static_method("exit", terminate)
        .static_method("addContinuousHandler", |call| {
            engine().events.add_continuous(call.arg(0).clone());
            Ok(Value::Void)
        })
        .static_method("removeContinuousHandler", |call| {
            engine().events.remove_continuous(call.arg(0));
            Ok(Value::Void)
        })
        .static_method("toActualColor", |call| Ok(actual_color(call.get(0)?).into()))
        .static_method("clearGraphicCache", |_| {
            engine().images.clear();
            Ok(Value::Void)
        })
        .static_method("touchImages", touch_images)
        .static_method("nullpo", |_| Err(Error::message("System.nullpo が呼ばれました")))
        .static_method("createUUID", |_| Ok(uuid().into()))
        .static_method("assignMessage", |_| Ok(true.into()))
        .static_method("doCompact", |_| Ok(Value::Void))
        .static_method("dumpHeap", |_| Ok(Value::Void))
        .static_method("inform", |call| {
            call.require(1)?;
            let caption = call.get_or(1, "Information".to_string())?;
            dialog::ask(Question::Inform, &call.get::<String>(0)?, &caption);
            Ok(Value::Void)
        })
        // 吉里吉里2 にだけある。取り消すと void を返す。
        .static_method("inputString", |call| {
            call.require(3)?;
            let [caption, prompt, initial] = [
                call.get::<String>(0)?,
                call.get::<String>(1)?,
                call.get::<String>(2)?,
            ];
            let request = text_box::Request {
                caption: &caption,
                prompt: &prompt,
                initial: &initial,
                is_multiline: false,
            };
            Ok(text_box::ask(request).map_or(Value::Void, |text| text.as_str().into()))
        })
        .static_method("getTickCount", |_| Ok(engine().platform.now().into()))
        .static_method("getKeyState", |call| {
            call.require(1)?;
            Ok(engine().is_key_down(call.get::<u32>(0)? as u16).into())
        })
        .static_method("shellExecute", |call| {
            let target = call.get::<String>(0)?;
            if engine().is_own_program(&target) {
                return Ok(engine().platform.restart(&call.get_or(1, String::new())?).into());
            }
            let is_web = target.starts_with("https://") || target.starts_with("http://");
            if is_web {
                engine().platform.open_url(&target);
            }
            Ok(is_web.into())
        })
        .static_method("system", |_| Ok((-1).into()))
        .static_method("readRegValue", |call| {
            Ok(registry::read(&call.get::<String>(0)?).map_or(Value::Void, Value::from))
        })
        .static_method("getArgument", |call| {
            let arguments = engine();
            let arguments = arguments.arguments.borrow();
            Ok(arguments
                .get(&call.get::<String>(0)?)
                .map_or(Value::Void, |value| value.as_str().into()))
        })
        .static_method("setArgument", |call| {
            engine().set_argument(call.get(0)?, call.get(1)?);
            Ok(Value::Void)
        })
        .static_method("createAppLock", |_| Ok(true.into()))
        .static_method("showVersion", |_| {
            dialog::ask(Question::Inform, &version_information(), "バージョン情報");
            Ok(Value::Void)
        })
        .static_property("versionString", |_| Ok(VERSION.into()), None)
        .static_property("versionInformation", |_| Ok(version_information().into()), None)
        .static_property(
            "eventDisabled",
            |_| Ok(engine().events.disabled.get().into()),
            Some(|call| {
                engine().events.disabled.set(call.get(0)?);
                Ok(Value::Void)
            }),
        )
        .static_property(
            "graphicCacheLimit",
            |_| Ok(engine().images.limit().into()),
            Some(|call| {
                engine().images.set_limit(call.get(0)?);
                Ok(Value::Void)
            }),
        )
        // 描く処理の分け方は自動で決めるので、値を覚えるだけにする。
        .static_property(
            "drawThreadNum",
            |_| {
                Ok(engine()
                    .argument("-drawthread")
                    .and_then(|count| count.parse::<i64>().ok())
                    .unwrap_or(0)
                    .into())
            },
            Some(|call| {
                engine()
                    .arguments
                    .borrow_mut()
                    .insert("-drawthread".into(), call.get(0)?);
                Ok(Value::Void)
            }),
        )
        .static_property(
            "processorNum",
            |_| Ok(std::thread::available_parallelism().map_or(1, usize::from).into()),
            None,
        )
        // スクリプトは OS ごとに処理を分けるため、原作と同じ環境を名乗る。
        .static_property("platformName", |_| Ok("Win32".into()), None)
        .static_property(
            "osName",
            |_| Ok(format!("Windows 10 (Build {})", os_build()).into()),
            None,
        )
        .static_property("exeBits", |_| Ok(32.into()), None)
        .static_property("osBits", |_| Ok(64.into()), None)
        .static_property(
            "touchDevice",
            |_| Ok(engine().platform.touch_device().into()),
            None,
        )
        .static_property("screenWidth", |_| Ok(screen(0)), None)
        .static_property("screenHeight", |_| Ok(screen(1)), None)
        .static_property("desktopLeft", |_| Ok(0.into()), None)
        .static_property("desktopTop", |_| Ok(0.into()), None)
        .static_property("desktopWidth", |_| Ok(screen(0)), None)
        .static_property("desktopHeight", |_| Ok(screen(1)), None)
        .static_property("exePath", |_| Ok(GAME_ROOT.into()), None)
        .static_property("exeName", |_| Ok(engine().executable_path().into()), None)
        .static_property(
            "personalPath",
            |_| Ok(format!("{USER_ROOT}documents/").into()),
            None,
        )
        .static_property("appDataPath", |_| Ok(format!("{USER_ROOT}appdata/").into()), None)
        .static_property(
            "savedGamesPath",
            |_| Ok(format!("{USER_ROOT}savedgames/").into()),
            None,
        )
        .static_property("dataPath", |_| Ok(engine().data_path().into()), None)
        .register(global);
    let system = global.get("System").expect("直前に登録したクラス");
    let system = system.object().expect("クラスはオブジェクト");
    for (name, value) in [
        ("title", Value::from("吉里吉里")),
        ("exitOnWindowClose", true.into()),
        ("exitOnNoWindowStartup", false.into()),
        ("exceptionHandler", Value::NULL),
        ("onActivate", Value::NULL),
        ("onDeactivate", Value::NULL),
    ] {
        system.define(name, value);
    }
}
