//! Relena Peacecraft market-data formula extensions.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{OnceLock, RwLock, mpsc};
use std::thread;
use std::time::Duration;

use gridcraft_core::{CellError, Value};
use gridcraft_functions::{Arg, Ctx, FnSpec};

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

    fn as_str(self) -> &'static str {
        match self {
            BloombergSource::Desktop => "desktop",
            BloombergSource::Bpipe => "bpipe",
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

static TRANSPORT: OnceLock<Result<mpsc::Sender<BdpRequest>, FeedError>> = OnceLock::new();

/// Starts the loopback JSON-lines client once and dispatches newly queued BDP requests to it.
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
                    let _ = publish_bdp_from(
                        request.source,
                        &request.symbol,
                        &request.field,
                        &request
                            .overrides
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect::<Vec<_>>(),
                        Value::Error(CellError::NA),
                    );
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
    let overrides: Vec<&str> = request
        .overrides
        .iter()
        .flat_map(|(name, value)| [name.as_str(), value.as_str()])
        .collect();
    let payload = serde_json::json!({
        "source": request.source.as_str(),
        "symbol": request.symbol,
        "field": request.field,
        "overrides": overrides,
    });
    let payload = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
    if payload.len() > 1_048_576 {
        return Ok(Err(
            "request exceeds the 1 MiB sidecar protocol limit".to_string()
        ));
    }
    stream
        .write_all(&payload)
        .map_err(|error| error.to_string())?;
    stream.write_all(b"\n").map_err(|error| error.to_string())?;

    let mut response = String::new();
    BufReader::new(stream)
        .take(1_048_577)
        .read_line(&mut response)
        .map_err(|error| error.to_string())?;
    if response.is_empty() {
        return Err("sidecar closed the connection without a response".to_string());
    }
    if response.len() > 1_048_576 {
        return Ok(Err(
            "sidecar response exceeds the 1 MiB protocol limit".to_string()
        ));
    }
    let response: serde_json::Value =
        serde_json::from_str(&response).map_err(|error| error.to_string())?;
    if response.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Ok(Err(response
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown Bloomberg error")
            .to_string()));
    }
    let Some(value) = response.get("value") else {
        return Ok(Err("sidecar response is missing `value`".to_string()));
    };
    Ok(json_to_value(value).map_err(|error| error.to_string()))
}

fn json_to_value(value: &serde_json::Value) -> Result<Value, String> {
    match value {
        serde_json::Value::Null => Ok(Value::Empty),
        serde_json::Value::Bool(value) => Ok(Value::Bool(*value)),
        serde_json::Value::Number(value) => value
            .as_f64()
            .filter(|value| value.is_finite())
            .map(Value::Number)
            .ok_or_else(|| "Bloomberg returned an invalid number".to_string()),
        serde_json::Value::String(value) => Ok(Value::text(value.clone())),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            Ok(Value::text(value.to_string()))
        }
    }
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
            let mut line = String::new();
            BufReader::new(&stream)
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            stream
                .write_all(b"{\"ok\":true,\"value\":12.5}\n")
                .map_err(|error| error.to_string())?;
            serde_json::from_str::<serde_json::Value>(&line).map_err(|error| error.to_string())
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
        let sent = server
            .join()
            .unwrap_or_else(|_| Err("server thread panicked".to_string()));
        assert_eq!(
            sent.ok(),
            Some(serde_json::json!({
                "source": "bpipe",
                "symbol": "IBM US Equity",
                "field": "PX_LAST",
                "overrides": ["PricingSource", "X"]
            }))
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
