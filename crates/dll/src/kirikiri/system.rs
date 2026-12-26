//! スクリプトの実行、ファイル、記録、例外などの関数。

use std::{cell::RefCell, collections::HashMap, time::Instant};

use krkrz_core::{
    engine::{engine, try_engine},
    storage::{extension, file_name, folder_name},
    text::{decode, default_encoding, encode},
};
use krkrz_tjs2::{Error, Object, Result, Str, Value, evaluate_from, execute_from};

use super::{
    object,
    value::{self, assign_text, narrow, text, wide, write_text},
    variant::{allocate, deallocate},
};
use crate::{
    filter::Registered,
    runtime::{Arguments, Cleanup, HostFunction, call, call_virtual, state, with},
    windows::create_stream,
};

const TRUE: u64 = 1;

fn name(arguments: &mut Arguments) -> String {
    text(arguments.long()).to_string()
}

/// 文字列を返す関数の値。場所は、最初の引数で渡される。
fn return_text(target: u32, content: &str) -> Result<u64> {
    write_text(target, &content.encode_utf16().collect::<Vec<_>>());
    Ok(target.into())
}

fn changed_name(arguments: &mut Arguments, change: fn(&str) -> String) -> Result<u64> {
    let (target, name) = (arguments.long(), name(arguments));
    return_text(target, &change(&name))
}

type Runner = fn(&Str, &str, usize, Option<&Object>) -> Result<Value>;

fn run_script(source: &Str, name: &str, line: usize, this: Option<&Object>) -> Result<Value> {
    execute_from(source.units(), name, line, this)
}

/// 引数は、`source`、名前と行 (あれば)、`this` (あれば)、結果の場所の順。
fn run(arguments: &mut Arguments, runner: Runner, has_place: bool, has_this: bool) -> Result<u64> {
    let source = text(arguments.long());
    let (name, line) = if has_place {
        (name(arguments), arguments.long() as usize)
    } else {
        (String::new(), 0)
    };
    let this = if has_this {
        object::find(arguments.long())
    } else {
        None
    };
    let result = arguments.long();
    value::assign(result, &runner(&source, &name, line, this.as_ref())?);
    Ok(0)
}

/// `%1` などを置き換えた文。
fn formatted(format: &Str, values: &[String]) -> String {
    let start = format.to_string();
    (1..).zip(values).fold(start, |text, (number, value)| {
        text.replace(&format!("%{number}"), value)
    })
}

fn fail(format: u32, values: &[String]) -> Result<u64> {
    Err(Error::message(formatted(&wide(format), values)))
}

/// 開いている、テキストの読み書き。
#[derive(Default)]
struct TextStreams {
    readers: RefCell<HashMap<u32, (Vec<u16>, usize)>>,
    writers: RefCell<HashMap<u32, TextWriter>>,
}

struct TextWriter {
    name: String,
    mode: String,
    content: Vec<u16>,
}

/// `methods` の関数を持つ、本体のオブジェクトを作る。
pub fn create_object(table_name: &str, methods: &[HostFunction]) -> u32 {
    with(|runtime| {
        let table = runtime.find_function(table_name).unwrap_or_else(|| {
            let table = runtime.table(table_name, Cleanup::Caller, methods);
            runtime.set_named_address(table_name, table);
            table
        });
        let object = runtime.allocate(4);
        runtime.memory().set_long(object, table);
        object
    })
}

const TEXT_READER: &[HostFunction] = &[
    // Read。大きさが 0 なら、残りのすべて。
    |a| {
        let (this, target, size) = (a.long(), a.long(), a.long() as usize);
        let streams = state::<TextStreams>();
        let part = {
            let mut readers = streams.readers.borrow_mut();
            let (content, position) = readers.get_mut(&this).ok_or(Error::InvalidObject)?;
            let rest = &content[*position..];
            let part = rest[..if size == 0 {
                rest.len()
            } else {
                size.min(rest.len())
            }]
                .to_vec();
            *position += part.len();
            part
        };
        assign_text(target, &part);
        Ok(part.len() as u64)
    },
    // Destruct
    |a| {
        let this = a.long();
        state::<TextStreams>().readers.borrow_mut().remove(&this);
        with(|runtime| runtime.release(this));
        Ok(0)
    },
];

const TEXT_WRITER: &[HostFunction] = &[
    // Write
    |a| {
        let (this, content) = (a.long(), text(a.long()));
        if let Some(writer) = state::<TextStreams>().writers.borrow_mut().get_mut(&this) {
            writer.content.extend_from_slice(content.units());
        }
        Ok(0)
    },
    // Destruct
    |a| {
        let this = a.long();
        let writer = state::<TextStreams>().writers.borrow_mut().remove(&this);
        with(|runtime| runtime.release(this));
        if let Some(writer) = writer {
            let bytes = encode(&writer.content, &writer.mode)?;
            engine().storage.borrow_mut().write(&writer.name, &bytes)?;
        }
        Ok(0)
    },
];

fn open_text(name: &str) -> Result<u64> {
    let bytes = engine().storage.borrow_mut().read(name)?;
    let content = decode(&bytes)?;
    let stream = create_object("iTJSTextReadStream", TEXT_READER);
    state::<TextStreams>()
        .readers
        .borrow_mut()
        .insert(stream, (content, 0));
    Ok(stream.into())
}

/// 毎回の更新で呼ぶ DLL の関数を、スクリプトの関数として登録したもの。
#[derive(Default)]
struct Continuous(RefCell<HashMap<u32, Value>>);

fn add_continuous(arguments: &mut Arguments) -> Result<u64> {
    let hook = arguments.long();
    let function = Value::from(Object::closure(move |given| {
        let time = given.arg(0).int()? as u64;
        call_virtual(hook, 0, &[time as u32, (time >> 32) as u32])?;
        Ok(Value::Void)
    }));
    let system = krkrz_tjs2::global().get("System")?;
    system
        .object()?
        .call("addContinuousHandler", std::slice::from_ref(&function))?;
    state::<Continuous>().0.borrow_mut().insert(hook, function);
    Ok(0)
}

fn remove_continuous(arguments: &mut Arguments) -> Result<u64> {
    let hook = arguments.long();
    let function = state::<Continuous>().0.borrow_mut().remove(&hook);
    if let Some(function) = function {
        let system = krkrz_tjs2::global().get("System")?;
        system.object()?.call("removeContinuousHandler", &[function])?;
    }
    Ok(0)
}

fn ignore(arguments: &mut Arguments) -> Result<u64> {
    arguments.long();
    Ok(0)
}

/// 例外を受け取る関数を付けて、DLL の関数を呼ぶ。
fn try_block(arguments: &mut Arguments) -> Result<u64> {
    let (body, catch, finally, data) = (
        arguments.long(),
        arguments.long(),
        arguments.long(),
        arguments.long(),
    );
    let result = match call(body, &[data]) {
        Ok(_) => Ok(0),
        Err(error) => {
            let description = with(|runtime| runtime.allocate(8));
            write_text(description, &"eTJSError".encode_utf16().collect::<Vec<_>>());
            write_text(
                description + 4,
                &error.to_string().encode_utf16().collect::<Vec<_>>(),
            );
            let answer = call(catch, &[data, description]);
            for part in [description, description + 4] {
                assign_text(part, &[]);
            }
            with(|runtime| runtime.release(description));
            match answer {
                Ok(throws_again) if throws_again & 0xff != 0 => Err(error),
                answer => answer.map(|_| 0),
            }
        }
    };
    if finally != 0 {
        call(finally, &[data])?;
    }
    result
}

fn log(arguments: &mut Arguments) -> Result<u64> {
    // 復号プラグインは、エンジンのないスレッドで動く。
    if let Some(engine) = try_engine() {
        engine.log(&name(arguments));
    }
    Ok(0)
}

fn write_longs<const COUNT: usize>(arguments: &mut Arguments, values: [u32; COUNT]) -> Result<u64> {
    for value in values {
        let address = arguments.long();
        with(|runtime| runtime.memory().set_long(address, value));
    }
    Ok(0)
}

fn exists(arguments: &mut Arguments) -> Result<u64> {
    let name = name(arguments);
    Ok(engine().storage.borrow_mut().find(&name).is_some().into())
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPExecuteBytecode(const tjs_uint8 *,size_t,iTJSDispatch2 *,tTJSVariant *,const tjs_char *)",
        |a| {
            let (content, size, context) = (a.long(), a.long(), object::find(a.long()));
            let (result, name) = (a.long(), a.long());
            let bytes = with(|runtime| runtime.memory().slice(content, size).map(<[u8]>::to_vec));
            let name = if name == 0 {
                String::new()
            } else {
                wide(name).to_string()
            };
            let program = krkrz_tjs2::load_program(&bytes.unwrap_or_default(), &name)?;
            let value = match program {
                Some(program) => program.invoke(&[], context.as_ref())?,
                None => return Err(Error::message("コンパイル済みスクリプトではありません")),
            };
            if result != 0 {
                value::assign(result, &value);
            }
            Ok(0)
        },
    ),
    ("void ::TVPExecuteScript(const ttstr &,tTJSVariant *)", |a| {
        run(a, run_script, false, false)
    }),
    (
        "void ::TVPExecuteScript(const ttstr &,iTJSDispatch2 *,tTJSVariant *)",
        |a| run(a, run_script, false, true),
    ),
    (
        "void ::TVPExecuteScript(const ttstr &,const ttstr &,tjs_int,tTJSVariant *)",
        |a| run(a, run_script, true, false),
    ),
    (
        "void ::TVPExecuteScript(const ttstr &,const ttstr &,tjs_int,iTJSDispatch2 *,tTJSVariant *)",
        |a| run(a, run_script, true, true),
    ),
    ("void ::TVPExecuteExpression(const ttstr &,tTJSVariant *)", |a| {
        run(a, evaluate_from, false, false)
    }),
    (
        "void ::TVPExecuteExpression(const ttstr &,iTJSDispatch2 *,tTJSVariant *)",
        |a| run(a, evaluate_from, false, true),
    ),
    (
        "void ::TVPExecuteExpression(const ttstr &,const ttstr &,tjs_int,tTJSVariant *)",
        |a| run(a, evaluate_from, true, false),
    ),
    (
        "void ::TVPExecuteExpression(const ttstr &,const ttstr &,tjs_int,iTJSDispatch2 *,tTJSVariant *)",
        |a| run(a, evaluate_from, true, true),
    ),
    (
        "void ::TVPExecuteStorage(const ttstr &,tTJSVariant *,bool,const tjs_char *)",
        |a| {
            let (name, result, is_expression, mode) = (name(a), a.long(), a.flag(), wide(a.long()));
            execute_storage(&name, None, result, is_expression, &mode)
        },
    ),
    (
        "void ::TVPExecuteStorage(const ttstr &,iTJSDispatch2 *,tTJSVariant *,bool,const tjs_char *)",
        |a| {
            let (name, this) = (name(a), object::find(a.long()));
            let (result, is_expression, mode) = (a.long(), a.flag(), wide(a.long()));
            execute_storage(&name, this, result, is_expression, &mode)
        },
    ),
    (
        "void ::TVPDoTryBlock(tTVPTryBlockFunction,tTVPCatchBlockFunction,tTVPFinallyBlockFunction,void *)",
        try_block,
    ),
    ("void ::TVPAddLog(const ttstr &)", log),
    ("void ::TVPAddImportantLog(const ttstr &)", |a| {
        if let Some(engine) = try_engine() {
            engine.log_important(&name(a));
        }
        Ok(0)
    }),
    (
        "void ::TVPSetXP3ArchiveExtractionFilter(tTVPXP3ArchiveExtractionFilter)",
        |a| {
            state::<Registered>().0.set(a.long());
            Ok(0)
        },
    ),
    ("void ::TVPThrowExceptionMessage(const tjs_char *)", |a| {
        fail(a.long(), &[])
    }),
    (
        "void ::TVPThrowExceptionMessage(const tjs_char *,const ttstr &)",
        |a| {
            let (format, value) = (a.long(), name(a));
            fail(format, &[value])
        },
    ),
    (
        "void ::TVPThrowExceptionMessage(const tjs_char *,const ttstr &,tjs_int)",
        |a| {
            let (format, value, number) = (a.long(), name(a), a.int());
            fail(format, &[value, number.to_string()])
        },
    ),
    (
        "void ::TVPThrowExceptionMessage(const tjs_char *,const ttstr &,const ttstr &)",
        |a| {
            let (format, first, second) = (a.long(), name(a), name(a));
            fail(format, &[first, second])
        },
    ),
    ("ttstr ::TVPFormatMessage(const tjs_char *,const ttstr &)", |a| {
        let (target, format, value) = (a.long(), wide(a.long()), name(a));
        return_text(target, &formatted(&format, &[value]))
    }),
    (
        "ttstr ::TVPFormatMessage(const tjs_char *,const ttstr &,const ttstr &)",
        |a| {
            let (target, format, first, second) = (a.long(), wide(a.long()), name(a), name(a));
            return_text(target, &formatted(&format, &[first, second]))
        },
    ),
    ("void ::TVPThrowPluginUnboundFunctionError(const char *)", |a| {
        Err(Error::message(format!(
            "DLL の使う関数 {} には対応していません",
            narrow(a.long())
        )))
    }),
    (
        "void ::TVPThrowPluginUnboundFunctionError(const tjs_char *)",
        |a| {
            Err(Error::message(format!(
                "DLL の使う関数 {} には対応していません",
                wide(a.long())
            )))
        },
    ),
    // 文の置き換えはしない。
    ("ttstr ::TJSGetMessageMapMessage(const tjs_char *)", |a| {
        let (target, name) = (a.long(), wide(a.long()));
        write_text(target, name.units());
        Ok(target.into())
    }),
    ("ttstr ::TJSMapGlobalStringMap(const ttstr &)", |a| {
        let (target, name) = (a.long(), text(a.long()));
        write_text(target, name.units());
        Ok(target.into())
    }),
    // ファイル
    ("bool ::TVPIsExistentStorage(const ttstr &)", exists),
    ("bool ::TVPIsExistentStorageNoSearch(const ttstr &)", exists),
    (
        "bool ::TVPIsExistentStorageNoSearchNoNormalize(const ttstr &)",
        exists,
    ),
    ("ttstr ::TVPNormalizeStorageName(const ttstr &)", |a| {
        changed_name(a, |name| engine().storage.borrow().normalize(name))
    }),
    ("ttstr ::TVPGetPlacedPath(const ttstr &)", |a| {
        changed_name(a, |name| {
            engine().storage.borrow_mut().find(name).unwrap_or_default()
        })
    }),
    ("ttstr ::TVPExtractStorageExt(const ttstr &)", |a| {
        changed_name(a, |name| extension(name).into())
    }),
    ("ttstr ::TVPExtractStorageName(const ttstr &)", |a| {
        changed_name(a, |name| file_name(name).into())
    }),
    ("ttstr ::TVPExtractStoragePath(const ttstr &)", |a| {
        changed_name(a, |name| folder_name(name).into())
    }),
    ("ttstr ::TVPChopStorageExt(const ttstr &)", |a| {
        changed_name(a, |name| name[..name.len() - extension(name).len()].into())
    }),
    ("void ::TVPGetLocalName(ttstr &)", |a| {
        let target = a.long();
        let name = text(target).to_string();
        let path = engine()
            .storage
            .borrow_mut()
            .real_path(&name)
            .ok_or_else(|| Error::message(format!("{name} をローカルファイル名に変換できません")))?;
        assign_text(target, &path.to_string_lossy().encode_utf16().collect::<Vec<_>>());
        Ok(0)
    }),
    ("ttstr ::TVPGetAppPath()", |a| {
        let path = engine().executable_path();
        return_text(a.long(), folder_name(&path))
    }),
    ("void ::TVPAddAutoPath(const ttstr &)", |a| {
        engine().storage.borrow_mut().add_auto_path(&name(a));
        Ok(0)
    }),
    ("void ::TVPRemoveAutoPath(const ttstr &)", |a| {
        engine().storage.borrow_mut().remove_auto_path(&name(a));
        Ok(0)
    }),
    ("void ::TVPClearStorageCaches()", |_| {
        engine().storage.borrow_mut().refresh();
        Ok(0)
    }),
    ("IStream * ::TVPCreateIStream(const ttstr &,tjs_uint32)", |a| {
        const READ: u32 = 0;
        const WRITE: u32 = 1;
        const ACCESS: u32 = 0xf;
        let (name, mode) = (name(a), a.long());
        // 作り直すとき以外は、今の中身から始める。
        let content = if mode & ACCESS == WRITE {
            Vec::new()
        } else {
            match engine().storage.borrow_mut().read(&name) {
                Ok(bytes) => bytes,
                // 開けないときは、0 を返す決まり。
                Err(_) => return Ok(0),
            }
        };
        Ok(create_stream(content, (mode & ACCESS != READ).then_some(name)).into())
    }),
    (
        "iTJSTextReadStream * ::TVPCreateTextStreamForRead(const ttstr &,const ttstr &)",
        |a| {
            let (name, _) = (name(a), a.long());
            open_text(&name)
        },
    ),
    (
        "iTJSTextReadStream * ::TVPCreateTextStreamForReadByEncoding(const ttstr &,const ttstr &,const ttstr &)",
        |a| {
            let (name, _, _) = (name(a), a.long(), a.long());
            open_text(&name)
        },
    ),
    (
        "iTJSTextWriteStream * ::TVPCreateTextStreamForWrite(const ttstr &,const ttstr &)",
        |a| {
            let writer = TextWriter {
                name: name(a),
                mode: name(a),
                content: Vec::new(),
            };
            let stream = create_object("iTJSTextWriteStream", TEXT_WRITER);
            state::<TextStreams>().writers.borrow_mut().insert(stream, writer);
            Ok(stream.into())
        },
    ),
    ("const tjs_char * ::TVPGetDefaultReadEncoding()", |_| {
        Ok(with(|runtime| {
            let bytes: Vec<u8> = default_encoding()
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            let address = runtime.allocate(bytes.len() as u32);
            runtime.memory().write_all(address, &bytes);
            address
        })
        .into())
    }),
    // そのほか
    ("void * ::TVP_malloc(size_t)", allocate),
    ("void ::TVP_free(void *)", deallocate),
    ("void * ::TJSAlignedAlloc(tjs_uint,tjs_uint)", |a| {
        // 割り当ては、いつも 16 の倍数から始まる。
        let result = allocate(a);
        a.long();
        result
    }),
    ("void ::TJSAlignedDealloc(void *)", deallocate),
    ("tjs_uint64 ::TVPGetTickCount()", |_| {
        thread_local!(static START: Instant = Instant::now());
        Ok(START.with(|start| start.elapsed().as_millis() as u64))
    }),
    // MMX を使う処理は選ばせず、普通の命令で計算させる。
    ("tjs_uint32 ::TVPGetCPUType()", |_| Ok(0)),
    ("tjs_int ::TVPGetProcessorNum()", |_| Ok(1)),
    ("tjs_int ::TVPGetThreadNum()", |_| Ok(1)),
    ("void ::TVPBeginThreadTask(tjs_int)", ignore),
    (
        "void ::TVPExecThreadTask(TVP_THREAD_TASK_FUNC,TVP_THREAD_PARAM)",
        |a| {
            let (function, data) = (a.long(), a.long());
            call(function, &[data])?;
            Ok(0)
        },
    ),
    ("void ::TVPEndThreadTask()", |_| Ok(0)),
    ("ttstr ::TVPGetPlatformName()", |a| return_text(a.long(), "Win32")),
    ("ttstr ::TVPGetOSName()", |a| return_text(a.long(), "Windows")),
    (
        "void ::TVPGetSystemVersion(tjs_int &,tjs_int &,tjs_int &,tjs_int &)",
        |a| write_longs(a, [1, 4, 0, 1]),
    ),
    ("void ::TVPGetTJSVersion(tjs_int &,tjs_int &,tjs_int &)", |a| {
        write_longs(a, [2, 4, 28])
    }),
    ("tjs_int ::TVPGetCommandLineArgumentGeneration()", |_| Ok(TRUE)),
    ("HWND ::TVPGetApplicationWindowHandle()", |_| Ok(0)),
    ("void ::TVPProcessApplicationMessages()", |_| Ok(0)),
    ("void ::TVPBreathe()", |_| Ok(0)),
    ("bool ::TVPGetBreathing()", |_| Ok(0)),
    ("void ::TVPPushEnvironNoise(const void *,tjs_int)", |a| {
        a.long();
        ignore(a)
    }),
    ("void ::TVPGetRandomBits128(void *)", |a| {
        let address = a.long();
        let bytes: [u8; 16] = std::array::from_fn(|_| (krkrz_tjs2::random() * 256.0) as u8);
        with(|runtime| runtime.memory().write(address, bytes));
        Ok(0)
    }),
    ("tjs_uint32 ::TVPToActualColor(tjs_uint32)", |a| {
        Ok((a.long() & 0xff_ffff).into())
    }),
    ("tjs_uint32 ::TVPFromActualColor(tjs_uint32)", |a| {
        Ok((a.long() & 0xff_ffff).into())
    }),
    (
        "void ::TVPAddContinuousEventHook(tTVPContinuousEventCallbackIntf *)",
        add_continuous,
    ),
    (
        "void ::TVPRemoveContinuousEventHook(tTVPContinuousEventCallbackIntf *)",
        remove_continuous,
    ),
    // メモリーを減らすための知らせは送らないので、登録は受け付けるだけにする。
    (
        "void ::TVPAddCompactEventHook(tTVPCompactEventCallbackIntf *)",
        ignore,
    ),
    (
        "void ::TVPRemoveCompactEventHook(tTVPCompactEventCallbackIntf *)",
        ignore,
    ),
];

fn execute_storage(
    name: &str,
    this: Option<Object>,
    result: u32,
    is_expression: bool,
    mode: &Str,
) -> Result<u64> {
    let (engine, mode) = (engine(), mode.to_string());
    let value = if is_expression {
        engine.evaluate_storage(name, &mode, this.as_ref())?
    } else {
        engine.execute_storage(name, &mode, this.as_ref())?
    };
    value::assign(result, &value);
    Ok(0)
}
