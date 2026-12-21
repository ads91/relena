//! Relena Peacecraft market-data formula extensions.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock, RwLock, mpsc};
use std::thread;
use std::time::Duration;

use gridcraft_core::{CellError, Value};
use gridcraft_functions::{Arg, Category, Ctx, FnSpec};

pub mod godel;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SubscriptionKey {
    provider: &'static str,
    source: BloombergSource,
    symbol: String,
    field: String,
    overrides: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BloombergSource {
    #[default]
    Desktop,
    Bpipe,
}

impl BloombergSource {
    fn parse(source: &str) -> Result<Self, CellError> {
        match source.trim().to_ascii_lowercase().as_str() {
            "desktop" | "terminal" => Ok(BloombergSource::Desktop),
            "bpipe" => Ok(BloombergSource::Bpipe),
            _ => Err(CellError::Value),
        }
    }
}

#[derive(Default)]
struct MarketStore {
    values: HashMap<SubscriptionKey, Value>,
    observed: HashSet<SubscriptionKey>,
    pending: HashSet<SubscriptionKey>,
    requests: VecDeque<SubscriptionKey>,
    updated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BdpRequest {
    pub source: BloombergSource,
    pub symbol: String,
    pub field: String,
    pub overrides: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedError {
    StorePoisoned,
    InvalidAddress(String),
    WorkerStart(String),
    SidecarStart(String),
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedError::StorePoisoned => f.write_str("Relena market-data store lock was poisoned"),
            FeedError::InvalidAddress(error) => {
                write!(f, "invalid Relena sidecar address: {error}")
            }
            FeedError::WorkerStart(error) => {
                write!(f, "could not start Relena transport worker: {error}")
            }
            FeedError::SidecarStart(error) => {
                write!(f, "could not start Bloomberg sidecar: {error}")
            }
        }
    }
}

fn store() -> &'static RwLock<MarketStore> {
    static STORE: OnceLock<RwLock<MarketStore>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(MarketStore::default()))
}

pub fn publish_bdp(symbol: &str, field: &str, value: Value) -> Result<(), FeedError> {
    publish_bdp_from(BloombergSource::default(), symbol, field, &[], value)
}

pub fn publish_bdp_with_overrides(
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
    value: Value,
) -> Result<(), FeedError> {
    publish_bdp_from(BloombergSource::default(), symbol, field, overrides, value)
}

pub fn publish_bdp_from(
    source: BloombergSource,
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
    value: Value,
) -> Result<(), FeedError> {
    let key = SubscriptionKey {
        provider: "bbg",
        source,
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    let mut store = store().write().map_err(|_| FeedError::StorePoisoned)?;
    store.pending.remove(&key);
    store.values.insert(key, value);
    store.updated = true;
    Ok(())
}

pub fn clear_bdp(symbol: &str, field: &str) -> Result<(), FeedError> {
    clear_bdp_with_overrides(symbol, field, &[])
}

pub fn clear_bdp_with_overrides(
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
) -> Result<(), FeedError> {
    clear_bdp_from(BloombergSource::default(), symbol, field, overrides)
}

pub fn clear_bdp_from(
    source: BloombergSource,
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
) -> Result<(), FeedError> {
    let key = SubscriptionKey {
        provider: "bbg",
        source,
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    let mut store = store().write().map_err(|_| FeedError::StorePoisoned)?;
    store.values.remove(&key);
    store.pending.remove(&key);
    store.observed.remove(&key);
    store.requests.retain(|request| request != &key);
    Ok(())
}

/// Number of distinct BDP keys evaluated since the process started.
pub fn subscription_count() -> Result<usize, FeedError> {
    store()
        .read()
        .map(|store| store.observed.len())
        .map_err(|_| FeedError::StorePoisoned)
}

/// Takes each newly observed key once. Requests remain pending until a provider publishes a
/// value, so repeated formula evaluation does not produce duplicate provider traffic.
pub fn take_bdp_requests() -> Result<Vec<BdpRequest>, FeedError> {
    let mut store = store().write().map_err(|_| FeedError::StorePoisoned)?;
    Ok(store
        .requests
        .drain(..)
        .map(|key| BdpRequest {
            source: key.source,
            symbol: key.symbol,
            field: key.field,
            overrides: key.overrides,
        })
        .collect())
}

pub fn has_queued_bdp_requests() -> Result<bool, FeedError> {
    store()
        .read()
        .map(|store| !store.requests.is_empty())
        .map_err(|_| FeedError::StorePoisoned)
}

/// Indicates that at least one provider value has arrived since the caller last checked.
pub fn take_update_flag() -> Result<bool, FeedError> {
    let mut store = store().write().map_err(|_| FeedError::StorePoisoned)?;
    Ok(std::mem::take(&mut store.updated))
}

/// Resolves all currently queued requests with the configured mock value.
///
/// The application calls this only when `RELENA_PROVIDER=mock`; production provider adapters
/// should consume [`take_bdp_requests`] and publish actual values instead.
pub fn mock_respond_to_pending(value: Value) -> Result<bool, FeedError> {
    let requests = take_bdp_requests()?;
    if requests.is_empty() {
        return Ok(false);
    }

    let mut store = store().write().map_err(|_| FeedError::StorePoisoned)?;
    for request in requests {
        let key = SubscriptionKey {
            provider: "bbg",
            source: request.source,
            symbol: request.symbol,
            field: request.field,
            overrides: request.overrides,
        };
        store.pending.remove(&key);
        store.values.insert(key, value.clone());
    }
    store.updated = true;
    Ok(true)
}

pub fn mock_respond_to_pending_number(value: f64) -> Result<bool, FeedError> {
    mock_respond_to_pending(Value::Number(value))
}

struct BloombergSidecarProcess {
    child: Child,
    _stdin: ChildStdin,
    address: String,
}

static SIDECAR_PROCESS: OnceLock<Result<Mutex<BloombergSidecarProcess>, String>> = OnceLock::new();

/// Starts the bundled native sidecar once. Its stdin pipe closes when GridCraft exits, which
/// tells the helper to shut down without leaving a background process behind.
pub fn ensure_bloomberg_sidecar_started() -> Result<String, FeedError> {
    if let Some(address) = std::env::var_os("RELENA_SIDECAR_ADDR") {
        let address = address
            .into_string()
            .map_err(|_| FeedError::SidecarStart("sidecar address is not valid Unicode".into()));
        let address = address?;
        address
            .parse::<SocketAddr>()
            .map_err(|error| FeedError::InvalidAddress(error.to_string()))?;
        return Ok(address);
    }

    let result = SIDECAR_PROCESS.get_or_init(|| {
        let executable = match std::env::var_os("RELENA_BLOOMBERG_SIDECAR") {
            Some(path) => std::path::PathBuf::from(path),
            None => {
                let current_exe = std::env::current_exe().map_err(|error| error.to_string())?;
                let directory = current_exe
                    .parent()
                    .ok_or_else(|| "GridCraft executable has no parent directory".to_string())?;
                #[cfg(windows)]
                let filename = "relena-bloomberg-sidecar.exe";
                #[cfg(not(windows))]
                let filename = "relena-bloomberg-sidecar";
                directory.join(filename)
            }
        };
        let mut command = Command::new(&executable);
        command
            .arg("--port")
            .arg("0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("{}: {error}", executable.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "sidecar stdin pipe was not available".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "sidecar stdout pipe was not available".to_string())?;
        let (ready_sender, ready_receiver) = mpsc::channel();
        thread::Builder::new()
            .name("relena-sidecar-startup".to_string())
            .spawn(move || {
                let mut line = String::new();
                let result = BufReader::new(stdout)
                    .read_line(&mut line)
                    .map(|_| line)
                    .map_err(|error| error.to_string());
                let _ = ready_sender.send(result);
            })
            .map_err(|error| format!("could not start sidecar readiness reader: {error}"))?;
        let ready_line = match ready_receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("sidecar did not become ready: {error}"));
            }
        };
        let port = ready_line
            .strip_prefix("READY ")
            .and_then(|port| port.trim().parse::<u16>().ok())
            .filter(|port| *port > 0)
            .ok_or_else(|| {
                let _ = child.kill();
                let _ = child.wait();
                format!("sidecar returned an invalid readiness line: {ready_line:?}")
            })?;
        Ok(Mutex::new(BloombergSidecarProcess {
            child,
            _stdin: stdin,
            address: format!("127.0.0.1:{port}"),
        }))
    });
    let mut process = result
        .as_ref()
        .map_err(|error| FeedError::SidecarStart(error.clone()))?
        .lock()
        .map_err(|_| FeedError::SidecarStart("sidecar process lock was poisoned".into()))?;
    if let Some(status) = process
        .child
        .try_wait()
        .map_err(|error| FeedError::SidecarStart(error.to_string()))?
    {
        return Err(FeedError::SidecarStart(format!(
            "sidecar exited unexpectedly with status {status}"
        )));
    }
    Ok(process.address.clone())
}

static TRANSPORT: OnceLock<Result<mpsc::Sender<BdpRequest>, FeedError>> = OnceLock::new();

/// Starts the loopback client once and dispatches newly queued BDP requests to it.
/// Network I/O and retries run on a worker thread, never during formula evaluation or UI logic.
pub fn dispatch_bdp_requests(address: &str) -> Result<usize, FeedError> {
    address
        .parse::<SocketAddr>()
        .map_err(|error| FeedError::InvalidAddress(error.to_string()))?;
    let sender = TRANSPORT.get_or_init(|| {
        let address = address.to_string();
        let (sender, receiver) = mpsc::channel::<BdpRequest>();
        let worker = thread::Builder::new()
            .name("relena-bloomberg-transport".to_string())
            .spawn(move || transport_worker(address, receiver))
            .map_err(|error| FeedError::WorkerStart(error.to_string()))?;
        drop(worker);
        Ok::<_, FeedError>(sender)
    });
    let sender = sender.as_ref().map_err(Clone::clone)?;
    let requests = take_bdp_requests()?;
    let mut dispatched = 0;
    for request in requests {
        if sender.send(request).is_ok() {
            dispatched += 1;
        }
    }
    Ok(dispatched)
}

fn transport_worker(address: String, receiver: mpsc::Receiver<BdpRequest>) {
    let address = match address.parse::<SocketAddr>() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("Relena sidecar address {address:?} is invalid: {error}");
            return;
        }
    };

    while let Ok(request) = receiver.recv() {
        let mut retry_delay = Duration::from_secs(1);
        loop {
            match request_sidecar(address, &request) {
                Ok(Ok(value)) => {
                    if let Err(error) = publish_bdp_from(
                        request.source,
                        &request.symbol,
                        &request.field,
                        &request
                            .overrides
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect::<Vec<_>>(),
                        value,
                    ) {
                        eprintln!("Relena could not publish Bloomberg response: {error}");
                    }
                    break;
                }
                Ok(Err(message)) => {
                    eprintln!(
                        "Bloomberg {:?} request for {} / {} failed: {message}",
                        request.source, request.symbol, request.field
                    );
                    if let Err(error) = publish_bdp_from(
                        request.source,
                        &request.symbol,
                        &request.field,
                        &request
                            .overrides
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect::<Vec<_>>(),
                        Value::Error(CellError::NA),
                    ) {
                        eprintln!("Relena could not publish Bloomberg request failure: {error}");
                    }
                    break;
                }
                Err(error) => {
                    eprintln!(
                        "Relena sidecar unavailable for {} / {}: {error}; retrying in {}s",
                        request.symbol,
                        request.field,
                        retry_delay.as_secs()
                    );
                    thread::sleep(retry_delay);
                    retry_delay = (retry_delay * 2).min(Duration::from_secs(30));
                }
            }
        }
    }
}

fn request_sidecar(
    address: SocketAddr,
    request: &BdpRequest,
) -> Result<Result<Value, String>, String> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(35)))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| error.to_string())?;
    let mut frame = Vec::new();
    if let Err(error) = write_request_frame(&mut frame, request) {
        return Ok(Err(error.to_string()));
    }
    if frame.len() > 1_048_576 {
        return Ok(Err(
            "request exceeds the 1 MiB sidecar protocol limit".to_string()
        ));
    }
    stream
        .write_all(&frame)
        .map_err(|error| error.to_string())?;
    read_response_frame(&mut stream)
}

fn write_request_frame(writer: &mut impl Write, request: &BdpRequest) -> std::io::Result<()> {
    writer.write_all(b"RBDP")?;
    writer.write_all(&[match request.source {
        BloombergSource::Desktop => 0,
        BloombergSource::Bpipe => 1,
    }])?;
    write_frame_string(writer, &request.symbol)?;
    write_frame_string(writer, &request.field)?;
    let override_count = u32::try_from(request.overrides.len())
        .map_err(|_| std::io::Error::other("too many Bloomberg overrides"))?;
    write_frame_u32(writer, override_count)?;
    for (name, value) in &request.overrides {
        write_frame_string(writer, name)?;
        write_frame_string(writer, value)?;
    }
    Ok(())
}

#[cfg(test)]
fn read_request_frame(reader: &mut impl Read) -> Result<BdpRequest, String> {
    let mut magic = [0; 4];
    reader
        .read_exact(&mut magic)
        .map_err(|error| error.to_string())?;
    if &magic != b"RBDP" {
        return Err("invalid sidecar request frame".to_string());
    }
    let mut source = [0];
    reader
        .read_exact(&mut source)
        .map_err(|error| error.to_string())?;
    let source = match source[0] {
        0 => BloombergSource::Desktop,
        1 => BloombergSource::Bpipe,
        _ => return Err("invalid Bloomberg source in request frame".to_string()),
    };
    let symbol = read_frame_string(reader)?;
    let field = read_frame_string(reader)?;
    let override_count = read_frame_u32(reader)? as usize;
    if override_count > 256 {
        return Err("sidecar request contains too many overrides".to_string());
    }
    let mut overrides = Vec::with_capacity(override_count);
    for _ in 0..override_count {
        overrides.push((read_frame_string(reader)?, read_frame_string(reader)?));
    }
    Ok(BdpRequest {
        source,
        symbol,
        field,
        overrides,
    })
}

fn read_response_frame(reader: &mut impl Read) -> Result<Result<Value, String>, String> {
    let mut magic = [0; 4];
    reader
        .read_exact(&mut magic)
        .map_err(|error| error.to_string())?;
    if &magic != b"RBRP" {
        return Err("invalid sidecar response frame".to_string());
    }
    let mut status = [0];
    reader
        .read_exact(&mut status)
        .map_err(|error| error.to_string())?;
    if status[0] != 0 {
        return Ok(Err(read_frame_string(reader)?));
    }
    let mut value_type = [0];
    reader
        .read_exact(&mut value_type)
        .map_err(|error| error.to_string())?;
    let value = read_frame_string(reader)?;
    let value = match value_type[0] {
        0 => {
            let number = value
                .parse::<f64>()
                .map_err(|error| format!("Bloomberg returned an invalid number: {error}"))?;
            if !number.is_finite() {
                return Ok(Err("Bloomberg returned a non-finite number".to_string()));
            }
            Value::Number(number)
        }
        1 => match value.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => return Ok(Err("Bloomberg returned an invalid boolean".to_string())),
        },
        2 if value.is_empty() => Value::Empty,
        3 => Value::text(value),
        _ => return Err("invalid value type in sidecar response".to_string()),
    };
    Ok(Ok(value))
}

fn write_frame_string(writer: &mut impl Write, value: &str) -> std::io::Result<()> {
    if value.len() > 1_048_576 {
        return Err(std::io::Error::other(
            "sidecar frame field exceeds the 1 MiB limit",
        ));
    }
    let length = u32::try_from(value.len())
        .map_err(|_| std::io::Error::other("sidecar frame field is too long"))?;
    write_frame_u32(writer, length)?;
    writer.write_all(value.as_bytes())
}

fn read_frame_string(reader: &mut impl Read) -> Result<String, String> {
    let length = read_frame_u32(reader)? as usize;
    if length > 1_048_576 {
        return Err("sidecar frame field exceeds the 1 MiB limit".to_string());
    }
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

fn write_frame_u32(writer: &mut impl Write, value: u32) -> std::io::Result<()> {
    writer.write_all(&value.to_be_bytes())
}

fn read_frame_u32(reader: &mut impl Read) -> Result<u32, String> {
    let mut bytes = [0; 4];
    reader
        .read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(u32::from_be_bytes(bytes))
}

fn text_arg(a: &[Arg], i: usize) -> Result<String, CellError> {
    let value = a.get(i).ok_or(CellError::Value)?.value.scalar();
    value
        .to_text()
        .map_err(|_| CellError::Value)
        .map(|text| text.to_string())
}

fn default_source() -> Result<BloombergSource, CellError> {
    match std::env::var("RELENA_BLOOMBERG_SOURCE") {
        Ok(source) => BloombergSource::parse(&source),
        Err(std::env::VarError::NotPresent) => Ok(BloombergSource::Desktop),
        Err(std::env::VarError::NotUnicode(_)) => Err(CellError::Value),
    }
}

fn key_from_args(
    a: &[Arg],
    source: BloombergSource,
    offset: usize,
) -> Result<SubscriptionKey, CellError> {
    let symbol = text_arg(a, offset)?;
    let field = text_arg(a, offset + 1)?;
    let mut overrides = Vec::new();
    let mut i = offset + 2;
    while i < a.len() {
        let name = text_arg(a, i)?;
        i += 1;
        let value = text_arg(a, i)?;
        i += 1;
        overrides.push((name, value));
    }

    Ok(SubscriptionKey {
        provider: "bbg",
        source,
        symbol,
        field,
        overrides,
    })
}

fn bdp(a: &[Arg], _c: &mut dyn Ctx) -> Result<Value, CellError> {
    let key = key_from_args(a, default_source()?, 0)?;
    bdp_key(key)
}

fn relena_bdp(a: &[Arg], _c: &mut dyn Ctx) -> Result<Value, CellError> {
    let source = BloombergSource::parse(&text_arg(a, 0)?)?;
    let key = key_from_args(a, source, 1)?;
    bdp_key(key)
}

fn bdp_key(key: SubscriptionKey) -> Result<Value, CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    store.observed.insert(key.clone());
    if let Some(value) = store.values.get(&key) {
        return Ok(value.clone());
    }
    if store.pending.insert(key.clone()) {
        store.requests.push_back(key);
    }
    Err(CellError::NA)
}

pub fn bdp_spec() -> FnSpec {
    FnSpec {
        name: "BDP",
        min_args: 2,
        max_args: usize::MAX,
        category: gridcraft_functions::Category::AddIn,
        volatile: true,
        scalar_args: &[true],
        value_args: &[],
        signature: "BDP(symbol, field, [override_name, override_value], ...)",
        description: "Returns a Bloomberg data point for a symbol and field.",
        imp: {
            fn w(a: &[Arg], c: &mut dyn Ctx) -> Value {
                match bdp(a, c) {
                    Ok(Value::Number(value)) if !value.is_finite() => Value::Error(CellError::Num),
                    Ok(Value::Text(value)) if value.encode_utf16().count() > 32_767 => {
                        Value::Error(CellError::Value)
                    }
                    Ok(value) => value,
                    Err(error) => Value::Error(error),
                }
            }
            w
        },
    }
}

pub fn relena_bdp_spec() -> FnSpec {
    FnSpec {
        name: "RELENA_BDP",
        min_args: 3,
        max_args: usize::MAX,
        category: gridcraft_functions::Category::AddIn,
        volatile: true,
        scalar_args: &[true],
        value_args: &[],
        signature: "RELENA_BDP(source, symbol, field, [override_name, override_value], ...)",
        description: "Returns a Bloomberg data point from the selected desktop or B-PIPE source.",
        imp: {
            fn w(a: &[Arg], c: &mut dyn Ctx) -> Value {
                match relena_bdp(a, c) {
                    Ok(Value::Number(value)) if !value.is_finite() => Value::Error(CellError::Num),
                    Ok(Value::Text(value)) if value.encode_utf16().count() > 32_767 => {
                        Value::Error(CellError::Value)
                    }
                    Ok(value) => value,
                    Err(error) => Value::Error(error),
                }
            }
            w
        },
    }
}

pub fn specs() -> Vec<FnSpec> {
    vec![bdp_spec(), relena_bdp_spec()]
        .into_iter()
        .chain(godel::specs())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_core::DateSystem;
    use std::sync::{Mutex, MutexGuard};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_lock() -> MutexGuard<'static, ()> {
        match TEST_LOCK.lock() {
            Ok(guard) => guard,
            Err(error) => error.into_inner(),
        }
    }

    struct TestCtx;

    impl Ctx for TestCtx {
        fn date_system(&self) -> DateSystem {
            DateSystem::D1900
        }

        fn now_serial(&self) -> f64 {
            0.0
        }

        fn random(&mut self) -> f64 {
            0.0
        }
    }

    fn eval_bdp(symbol: &str, field: &str) -> Value {
        let args = [Arg::val(Value::from(symbol)), Arg::val(Value::from(field))];
        let mut context = TestCtx;
        (bdp_spec().imp)(&args, &mut context)
    }

    fn eval_relena_bdp(source: &str, symbol: &str, field: &str) -> Value {
        let args = [
            Arg::val(Value::from(source)),
            Arg::val(Value::from(symbol)),
            Arg::val(Value::from(field)),
        ];
        let mut context = TestCtx;
        (relena_bdp_spec().imp)(&args, &mut context)
    }

    #[test]
    fn bdp_spec_is_named_for_formula_registry() {
        let _guard = test_lock();
        let spec = bdp_spec();
        assert_eq!(spec.name, "BDP");
        assert_eq!(spec.min_args, 2);
    }

    #[test]
    fn explicit_formula_selects_bloomberg_source() {
        let _guard = test_lock();
        assert_eq!(
            eval_relena_bdp("bpipe", "SOURCE TEST Equity", "PX_LAST"),
            Value::Error(CellError::NA)
        );
        let requests = take_bdp_requests().unwrap_or_default();
        assert!(requests.iter().any(|request| {
            request.source == BloombergSource::Bpipe && request.symbol == "SOURCE TEST Equity"
        }));
    }

    #[test]
    fn invalid_bloomberg_source_is_rejected() {
        let _guard = test_lock();
        assert_eq!(
            eval_relena_bdp("other", "TEST Equity", "PX_LAST"),
            Value::Error(CellError::Value)
        );
    }

    #[test]
    fn sidecar_transport_sends_source_and_flattened_overrides() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").ok();
        assert!(listener.is_some(), "could not bind test listener");
        let Some(listener) = listener else { return };
        let address = listener.local_addr().ok();
        assert!(address.is_some(), "could not read test listener address");
        let Some(address) = address else { return };
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
            let request = read_request_frame(&mut stream)?;
            stream
                .write_all(b"RBRP\0\0")
                .map_err(|error| error.to_string())?;
            write_frame_string(&mut stream, "12.5").map_err(|error| error.to_string())?;
            Ok::<_, String>(request)
        });
        let request = BdpRequest {
            source: BloombergSource::Bpipe,
            symbol: "IBM US Equity".to_string(),
            field: "PX_LAST".to_string(),
            overrides: vec![("PricingSource".to_string(), "X".to_string())],
        };

        assert_eq!(
            request_sidecar(address, &request),
            Ok(Ok(Value::Number(12.5)))
        );
        let received = server
            .join()
            .unwrap_or_else(|_| Err("server thread panicked".to_string()));
        assert_eq!(received.ok(), Some(request));
    }

    #[test]
    fn sidecar_response_decodes_scalar_values_and_provider_errors() {
        let mut number = b"RBRP\0\0".to_vec();
        write_frame_string(&mut number, "123.75").unwrap();
        assert_eq!(
            read_response_frame(&mut number.as_slice()),
            Ok(Ok(Value::Number(123.75)))
        );

        let mut boolean = b"RBRP\0\x01".to_vec();
        write_frame_string(&mut boolean, "true").unwrap();
        assert_eq!(
            read_response_frame(&mut boolean.as_slice()),
            Ok(Ok(Value::Bool(true)))
        );

        let mut text = b"RBRP\0\x03".to_vec();
        write_frame_string(&mut text, "IBM").unwrap();
        assert_eq!(
            read_response_frame(&mut text.as_slice()),
            Ok(Ok(Value::text("IBM")))
        );

        let mut empty = b"RBRP\0\x02".to_vec();
        write_frame_string(&mut empty, "").unwrap();
        assert_eq!(
            read_response_frame(&mut empty.as_slice()),
            Ok(Ok(Value::Empty))
        );

        let mut error = b"RBRP\x01".to_vec();
        write_frame_string(&mut error, "no entitlement").unwrap();
        assert_eq!(
            read_response_frame(&mut error.as_slice()),
            Ok(Err("no entitlement".to_string()))
        );
    }

    #[test]
    fn sidecar_transport_reports_invalid_address() {
        assert!(matches!(
            dispatch_bdp_requests("not-an-address"),
            Err(FeedError::InvalidAddress(_))
        ));
    }

    #[test]
    #[ignore = "requires the Bloomberg native sidecar binary"]
    fn bundled_native_sidecar_starts_and_exchanges_requests() {
        let address = ensure_bloomberg_sidecar_started().expect("native sidecar should start");
        let address = address
            .parse::<SocketAddr>()
            .expect("sidecar should report a socket address");
        let request = BdpRequest {
            source: BloombergSource::Bpipe,
            symbol: "IBM US Equity".to_string(),
            field: "PX_LAST".to_string(),
            overrides: Vec::new(),
        };
        assert_eq!(
            request_sidecar(address, &request),
            Ok(Err("B-PIPE host is not configured".to_string()))
        );
    }

    #[test]
    fn bdp_store_supports_publishing_and_clearing() {
        let _guard = test_lock();
        assert!(publish_bdp("TEST Equity", "PX_LAST", Value::Number(123.45)).is_ok());

        let key = SubscriptionKey {
            provider: "bbg",
            source: BloombergSource::Desktop,
            symbol: "TEST Equity".to_string(),
            field: "PX_LAST".to_string(),
            overrides: Vec::new(),
        };
        assert_eq!(
            store()
                .read()
                .ok()
                .and_then(|store| store.values.get(&key).cloned()),
            Some(Value::Number(123.45))
        );

        assert!(clear_bdp("TEST Equity", "PX_LAST").is_ok());
        assert!(
            store()
                .read()
                .ok()
                .is_none_or(|store| !store.values.contains_key(&key))
        );
    }

    #[test]
    fn bdp_store_supports_override_keys() {
        let _guard = test_lock();
        assert!(
            publish_bdp_with_overrides(
                "TEST Bond",
                "YLD_YTM_BID",
                &[("PricingSource", "X")],
                Value::Number(4.25),
            )
            .is_ok()
        );

        let key = SubscriptionKey {
            provider: "bbg",
            source: BloombergSource::Desktop,
            symbol: "TEST Bond".to_string(),
            field: "YLD_YTM_BID".to_string(),
            overrides: vec![("PricingSource".to_string(), "X".to_string())],
        };
        assert_eq!(
            store()
                .read()
                .ok()
                .and_then(|store| store.values.get(&key).cloned()),
            Some(Value::Number(4.25))
        );

        assert!(
            clear_bdp_with_overrides("TEST Bond", "YLD_YTM_BID", &[("PricingSource", "X")]).is_ok()
        );
    }

    #[test]
    fn missing_bdp_value_queues_only_one_request_until_published() {
        let _guard = test_lock();
        let symbol = "QUEUE TEST Equity";
        assert!(clear_bdp(symbol, "PX_LAST").is_ok());
        assert_eq!(eval_bdp(symbol, "PX_LAST"), Value::Error(CellError::NA));
        assert_eq!(eval_bdp(symbol, "PX_LAST"), Value::Error(CellError::NA));

        let requests = take_bdp_requests().unwrap_or_default();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.symbol == symbol)
                .count(),
            1
        );
        assert!(publish_bdp(symbol, "PX_LAST", Value::Number(42.0)).is_ok());
        assert_eq!(eval_bdp(symbol, "PX_LAST"), Value::Number(42.0));
    }

    #[test]
    fn mock_response_resolves_pending_formula_value() {
        let _guard = test_lock();
        let symbol = "MOCK TEST Equity";
        assert!(clear_bdp(symbol, "PX_LAST").is_ok());
        assert_eq!(eval_bdp(symbol, "PX_LAST"), Value::Error(CellError::NA));
        assert_eq!(mock_respond_to_pending(Value::Number(101.25)), Ok(true));
        assert_eq!(eval_bdp(symbol, "PX_LAST"), Value::Number(101.25));
        assert_eq!(take_update_flag(), Ok(true));
    }
}
