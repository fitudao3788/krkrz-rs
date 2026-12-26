//! Windows の音声合成 (SAPI)。

use std::{
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};

use krkrz_core::platform::Voice;
use windows::Win32::{
    Foundation::VARIANT_FALSE,
    Media::Speech::{
        ISpeechFileStream, ISpeechObjectToken, ISpeechVoice, SAFT48kHz16BitMono, SSFMCreateForWrite,
        SVSFDefault, SVSFIsXML,
    },
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
};
use windows_core::{BSTR, GUID, Result};

const VOICE: GUID = GUID::from_u128(0x96749377_3391_11d2_9ee3_00c04f797396);
const FILE_STREAM: GUID = GUID::from_u128(0x947812b3_2ae1_4644_ba86_9e90ded7ec91);

fn open() -> Result<ISpeechVoice> {
    // SAFETY: COM の普通の呼び出し。初期化が済んでいるスレッドで呼び直しても、害はない。
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&VOICE, None, CLSCTX_ALL)
    }
}

fn tokens(voice: &ISpeechVoice) -> Result<Vec<ISpeechObjectToken>> {
    // SAFETY: 番号は、項目の数より小さい。
    unsafe {
        let tokens = voice.GetVoices(&BSTR::new(), &BSTR::new())?;
        (0..tokens.Count()?).map(|index| tokens.Item(index)).collect()
    }
}

fn describe(token: &ISpeechObjectToken) -> Result<Voice> {
    // SAFETY: COM の普通の呼び出し。
    unsafe {
        Ok(Voice {
            id: token.Id()?.to_string(),
            name: token.GetDescription(0)?.to_string(),
            language: token.GetAttribute(&BSTR::from("Language"))?.to_string(),
        })
    }
}

pub fn voices() -> Result<Vec<Voice>> {
    let voice = open()?;
    // SAFETY: COM の普通の呼び出し。
    let standard = unsafe { voice.Voice()?.Id()?.to_string() };
    let mut voices: Vec<_> = tokens(&voice)?
        .iter()
        .filter_map(|token| describe(token).ok())
        .collect();
    voices.sort_by_key(|voice| voice.id != standard);
    Ok(voices)
}

fn save(id: &str, text: &str, is_marked_up: bool, file: &Path) -> Result<()> {
    let voice = open()?;
    let chosen = tokens(&voice)?.into_iter().find(|token| {
        // SAFETY: COM の普通の呼び出し。
        unsafe { token.Id() }.is_ok_and(|token| token == id)
    });
    let flags = if is_marked_up { SVSFIsXML } else { SVSFDefault };
    // SAFETY: COM の普通の呼び出し。`Speak` は読み終わるまで返らない。
    unsafe {
        if let Some(chosen) = &chosen {
            voice.putref_Voice(chosen)?;
        }
        let stream: ISpeechFileStream = CoCreateInstance(&FILE_STREAM, None, CLSCTX_ALL)?;
        stream.Format()?.SetType(SAFT48kHz16BitMono)?;
        stream.Open(
            &BSTR::from(file.to_string_lossy().as_ref()),
            SSFMCreateForWrite,
            VARIANT_FALSE,
        )?;
        voice.putref_AudioOutputStream(&stream)?;
        let spoken = voice.Speak(&BSTR::from(text), flags);
        stream.Close()?;
        spoken.map(|_| ())
    }
}

/// SAPI はファイルにしか WAV の形で書けないので、一時ファイルを通す。
pub fn speak(id: &str, text: &str, is_marked_up: bool) -> std::result::Result<Vec<u8>, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("krkrz-speech-{}-{number}.wav", std::process::id());
    let file = std::env::temp_dir().join(name);
    let saved = save(id, text, is_marked_up, &file).map_err(|error| error.to_string());
    let bytes = saved.and_then(|()| std::fs::read(&file).map_err(|error| error.to_string()));
    let _ = std::fs::remove_file(&file);
    bytes
}
