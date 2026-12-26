//! ゲームの復号プラグイン (`.tpm`) が本体に登録する、復号の処理を使う。
//!
//! アーカイブはどのスレッドからも読まれるので、プラグインは専用のスレッドで動かす。
//! 本体より遅いので、同じように複数のスレッドから呼んで、分けて復号する。

use std::{
    cell::Cell,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

use krkrz_xp3::{Cipher, Decryptor};

use crate::{
    kirikiri,
    runtime::{self, state, with},
};

/// 一度に渡す大きさの上限と、分けるときの下限。
const LARGEST_PART: usize = 0x1_0000;
const SMALLEST_PART: usize = 0x2000;
const MOST_WORKERS: usize = 8;
/// `tTVPXP3ExtractionFilterInfo` の大きさ。
const INFO_SIZE: u32 = 24;

/// プラグインが登録した関数。
#[derive(Default)]
pub struct Registered(pub Cell<u32>);

// スクリプトの例外はスレッドを越えられないので、エラーは文にして返す。
type Answer<T> = Result<T, String>;

struct Request {
    offset: u64,
    hash: u32,
    data: Vec<u8>,
    reply: Sender<Answer<Vec<u8>>>,
}

struct Plugin {
    name: String,
    file: Vec<u8>,
    cache: Option<PathBuf>,
}

pub struct PluginCipher(Arc<Pool>);

/// 依頼を受け付けるスレッドの集まり。
struct Pool {
    requests: Sender<Request>,
    workers: usize,
}

impl PluginCipher {
    /// `name` は拡張子を除いた名前。`cache` は中間コードを残すフォルダー。
    /// プラグインが復号の処理を登録しなければ `None`。
    pub fn load(name: &str, file: Vec<u8>, cache: Option<PathBuf>) -> io::Result<Option<Self>> {
        let plugin = Arc::new(Plugin {
            name: name.to_ascii_lowercase(),
            file,
            cache,
        });
        let (requests, received) = channel();
        let received = Arc::new(Mutex::new(received));
        if !start_worker(plugin.clone(), received.clone())? {
            return Ok(None);
        }
        // 2 本目からは、1 本目が残した中間コードを使える。
        let workers = thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MOST_WORKERS);
        for _ in 1..workers {
            start_worker(plugin.clone(), received.clone())?;
        }
        Ok(Some(Self(Arc::new(Pool { requests, workers }))))
    }
}

impl Pool {
    fn apply(&self, hash: u32, offset: u64, data: &mut [u8]) -> Answer<()> {
        const STOPPED: &str = "復号プラグインが止まっています";
        let size = data
            .len()
            .div_ceil(self.workers)
            .clamp(SMALLEST_PART, LARGEST_PART);
        let mut answers = Vec::new();
        for (index, part) in data.chunks(size).enumerate() {
            let (reply, answer) = channel();
            let request = Request {
                offset: offset + (index * size) as u64,
                hash,
                data: part.to_vec(),
                reply,
            };
            self.requests.send(request).map_err(|_| STOPPED)?;
            answers.push(answer);
        }
        for (part, answer) in data.chunks_mut(size).zip(answers) {
            part.copy_from_slice(&answer.recv().map_err(|_| STOPPED)??);
        }
        Ok(())
    }
}

/// プラグインを読み込んだスレッドを始める。復号の処理が登録されたかを返す。
fn start_worker(plugin: Arc<Plugin>, requests: Arc<Mutex<Receiver<Request>>>) -> io::Result<bool> {
    let (ready, loaded) = channel();
    thread::Builder::new()
        .name("xp3filter".into())
        .spawn(move || serve(&plugin, ready, &requests))?;
    loaded
        .recv()
        .map_err(|_| io::Error::other("復号プラグインの読み込み中に止まりました"))?
        .map_err(io::Error::other)
}

fn serve(plugin: &Plugin, ready: Sender<Answer<bool>>, requests: &Mutex<Receiver<Request>>) {
    let loaded = runtime::load(&plugin.name, &plugin.file, plugin.cache.clone())
        .and_then(|()| kirikiri::link(&plugin.name))
        .map(|()| state::<Registered>().0.get())
        .map_err(|error| error.to_string());
    let filter = *loaded.as_ref().unwrap_or(&0);
    let _ = ready.send(loaded.map(|filter| filter != 0));
    if filter == 0 {
        return;
    }
    let [info, buffer] = with(|runtime| [INFO_SIZE, LARGEST_PART as u32].map(|size| runtime.allocate(size)));
    // 次の依頼を受け取るまでだけ、ほかのスレッドを待たせる。
    let next = || requests.lock().ok()?.recv().ok();
    while let Some(mut request) = next() {
        let answer = call_filter(filter, info, buffer, &mut request).map(|()| request.data);
        let _ = request.reply.send(answer);
    }
}

fn call_filter(filter: u32, info: u32, buffer: u32, request: &mut Request) -> Answer<()> {
    if info == 0 || buffer == 0 {
        return Err("復号に使うメモリーが足りません".into());
    }
    let size = request.data.len() as u32;
    with(|runtime| {
        let memory = runtime.memory();
        memory.write_all(buffer, &request.data);
        let fields = [
            INFO_SIZE,
            request.offset as u32,
            (request.offset >> 32) as u32,
            buffer,
            size,
            request.hash,
        ];
        for (index, value) in (0..).zip(fields) {
            memory.set_long(info + index * 4, value);
        }
    });
    runtime::call(filter, &[info]).map_err(|error| error.to_string())?;
    with(|runtime| {
        let output = runtime.memory().slice(buffer, size).unwrap_or_default();
        request.data.copy_from_slice(output);
    });
    Ok(())
}

impl Cipher for PluginCipher {
    fn decryptor(&self, hash: u32) -> Box<dyn Decryptor> {
        Box::new(PluginDecryptor {
            pool: self.0.clone(),
            hash,
        })
    }

    fn applies_to_all(&self) -> bool {
        true
    }
}

struct PluginDecryptor {
    pool: Arc<Pool>,
    hash: u32,
}

impl Decryptor for PluginDecryptor {
    fn decrypt(&self, offset: u64, data: &mut [u8]) {
        if let Err(error) = self.pool.apply(self.hash, offset, data) {
            eprintln!("復号プラグイン: {error}");
        }
    }
}
