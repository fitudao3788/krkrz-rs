//! ゲームのスクリプトをすべてメモリ上で読み込み、処理系が受け付けない箇所を調べる。内容は表示しない。

use std::{collections::BTreeMap, error::Error, fs, io::Read, path::Path, sync::Arc};

use krkrz_core::text;
use krkrz_cxdec::{CxCipher, Parameters};
use krkrz_xp3::{Archive, Cipher};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let folder = std::env::args_os()
        .nth(1)
        .ok_or("使い方: script-check <ゲームのフォルダー>")?;
    let paths = fs::read_dir(Path::new(&folder))?
        .map(|item| Ok(item?.path()))
        .collect::<Result<Vec<_>>>()?;
    let extension = |path: &Path, wanted: &str| {
        path.extension()
            .is_some_and(|found| found.eq_ignore_ascii_case(wanted))
    };
    let parameters = paths
        .iter()
        .filter(|path| extension(path, "exe"))
        .find_map(|path| Parameters::from_executable(&fs::read(path).ok()?).ok())
        .ok_or("対応する実行ファイルがありません")?;
    let cipher: Arc<dyn Cipher> = Arc::new(CxCipher::new(parameters));
    // 構文木の入れ子が深いため、広いスタックで動かす。
    let checker = std::thread::Builder::new().stack_size(256 << 20).spawn(move || {
        krkrz_tjs2::initialize();
        let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for path in paths.iter().filter(|path| extension(path, "xp3")) {
            let Ok(archive) = Archive::open(path, Some(cipher.clone())) else {
                continue;
            };
            for entry in archive
                .entries()
                .iter()
                .filter(|entry| entry.name.to_lowercase().ends_with(".tjs"))
            {
                let mut bytes = Vec::new();
                let read = archive
                    .reader(entry)
                    .and_then(|mut reader| reader.read_to_end(&mut bytes));
                let (kind, result) = if let Err(error) = read {
                    ("読み込み", Err(error.to_string()))
                } else if bytes.starts_with(b"TJS2100\0") {
                    let program = krkrz_tjs2::load_program(&bytes, &entry.name);
                    (
                        "コンパイル済み",
                        program.map(|_| ()).map_err(|error| error.to_string()),
                    )
                } else {
                    let source = text::decode(&bytes).unwrap_or_default();
                    let compiled = krkrz_tjs2::compile(&source, &entry.name).or_else(|error| {
                        krkrz_tjs2::compile_expression(&source, &entry.name).map_err(|_| error)
                    });
                    ("ソース", compiled.map(|_| ()).map_err(|error| error.to_string()))
                };
                let count = counts.entry(kind).or_default();
                count.0 += 1;
                if let Err(error) = result {
                    count.1 += 1;
                    println!("{}: {error}", entry.name);
                }
            }
        }
        for (kind, (total, failed)) in counts {
            println!("{kind}: {total} 件中 {failed} 件が失敗");
        }
    })?;
    checker.join().map_err(|_| "検査が異常終了しました")?;
    Ok(())
}
