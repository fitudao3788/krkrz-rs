//! コマンドラインの指定。

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use krkrz_core::storage::LocalFolder;

pub const USAGE: &str = "使い方: krkrz-player [ゲームのフォルダーか、その中のアーカイブか実行ファイル] [--save 書き込み用のフォルダー] [--fullscreen] [--log]\n\
    フォルダーを省くと、プレイヤーと同じ場所か、今いる場所のゲームを動かします。";

pub struct Options {
    pub game: PathBuf,
    pub writable: PathBuf,
    pub is_full_screen: bool,
    /// スクリプトの記録を標準出力に出す。
    pub shows_log: bool,
    /// 確認用。ウィンドウも音も出さずに動かし、速さを表示する。
    pub check: Option<Check>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub duration: Duration,
    /// 左クリックする時刻と位置。早い順。
    pub clicks: Vec<(Duration, i32, i32)>,
    /// クリックの直前と終了時の画面を、番号を付けて PNG で残すフォルダー。
    pub pictures: Option<PathBuf>,
}

impl Check {
    /// `30` または `30:20=80,70:25=273,135` (秒数と、クリックする秒と位置)。
    fn parse(text: &str) -> Option<Self> {
        let seconds = |text: &str| Duration::try_from_secs_f64(text.parse().ok()?).ok();
        let mut parts = text.split(':');
        let duration = seconds(parts.next()?)?;
        let clicks = parts.map(|part| {
            let (time, position) = part.split_once('=')?;
            let (x, y) = position.split_once(',')?;
            Some((seconds(time)?, x.parse().ok()?, y.parse().ok()?))
        });
        let mut clicks = clicks.collect::<Option<Vec<_>>>()?;
        clicks.sort();
        Some(Self {
            duration,
            clicks,
            pictures: None,
        })
    }
}

fn find_game() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from));
    [beside, std::env::current_dir().ok()]
        .into_iter()
        .flatten()
        .find(|folder| krkrz_launcher::is_game(&LocalFolder::new(folder)))
}

/// ゲームごとに分けた、利用者のデータ用のフォルダー。
fn default_writable(game: &Path) -> Option<PathBuf> {
    let game = game.canonicalize().ok()?;
    let folder = if game.is_file() { game.parent()? } else { &game };
    let name = folder.file_name()?;
    Some(dirs::data_local_dir()?.join("krkrz-rs").join(name))
}

impl Options {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut arguments = arguments.into_iter();
        let (mut game, mut writable, mut is_full_screen, mut shows_log) = (None, None, false, false);
        let (mut check, mut pictures) = (None, None);
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--save") => writable = Some(PathBuf::from(arguments.next().ok_or(USAGE)?)),
                Some("--fullscreen") => is_full_screen = true,
                Some("--log") => shows_log = true,
                Some("--check") => {
                    check = Some(
                        arguments
                            .next()
                            .and_then(|value| Check::parse(value.to_str()?))
                            .ok_or(USAGE)?,
                    );
                }
                Some("--check-pictures") => pictures = Some(PathBuf::from(arguments.next().ok_or(USAGE)?)),
                Some(name) if name.starts_with("--") => {
                    return Err(format!("{name} という指定はありません\n{USAGE}"));
                }
                _ if game.is_none() => game = Some(PathBuf::from(argument)),
                _ => return Err(USAGE.into()),
            }
        }
        let check = check.map(|check| Check { pictures, ..check });
        let game = game.or_else(find_game).ok_or(USAGE)?;
        let writable = writable
            .or_else(|| default_writable(&game))
            .ok_or("書き込み用のフォルダーを --save で指定してください")?;
        Ok(Self {
            game,
            writable,
            is_full_screen,
            shows_log,
            check,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_check() {
        let seconds = Duration::from_secs_f64;
        let expected = Check {
            duration: seconds(30.0),
            clicks: vec![(seconds(2.5), 1, 2), (seconds(20.0), 80, 70)],
            pictures: None,
        };
        assert_eq!(Check::parse("30:20=80,70:2.5=1,2"), Some(expected));
        assert_eq!(Check::parse("30:20"), None);
        assert_eq!(Check::parse("-1"), None);
    }

    #[test]
    fn rejects_unknown_option() {
        assert!(Options::parse(["--unknown".into()]).is_err());
    }
}
