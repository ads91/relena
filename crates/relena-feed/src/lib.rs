//! Relena Peacecraft market-data formula extensions.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{OnceLock, RwLock};

use gridcraft_core::{CellError, Value};
use gridcraft_functions::{Arg, Ctx, FnSpec};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SubscriptionKey {
    provider: &'static str,
    symbol: String,
    field: String,
    overrides: Vec<(String, String)>,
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
    pub symbol: String,
    pub field: String,
    pub overrides: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedError;

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Relena market-data store lock was poisoned")
    }
}

fn store() -> &'static RwLock<MarketStore> {
    static STORE: OnceLock<RwLock<MarketStore>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(MarketStore::default()))
}

pub fn publish_bdp(symbol: &str, field: &str, value: Value) -> Result<(), FeedError> {
    publish_bdp_with_overrides(symbol, field, &[], value)
}

pub fn publish_bdp_with_overrides(
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
    value: Value,
) -> Result<(), FeedError> {
    let key = SubscriptionKey {
        provider: "bbg",
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    let mut store = store().write().map_err(|_| FeedError)?;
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
    let key = SubscriptionKey {
        provider: "bbg",
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    let mut store = store().write().map_err(|_| FeedError)?;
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
        .map_err(|_| FeedError)
}

/// Takes each newly observed key once. Requests remain pending until a provider publishes a
/// value, so repeated formula evaluation does not produce duplicate provider traffic.
pub fn take_bdp_requests() -> Result<Vec<BdpRequest>, FeedError> {
    let mut store = store().write().map_err(|_| FeedError)?;
    Ok(store
        .requests
        .drain(..)
        .map(|key| BdpRequest {
            symbol: key.symbol,
            field: key.field,
            overrides: key.overrides,
        })
        .collect())
}

/// Indicates that at least one provider value has arrived since the caller last checked.
pub fn take_update_flag() -> Result<bool, FeedError> {
    let mut store = store().write().map_err(|_| FeedError)?;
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

    let mut store = store().write().map_err(|_| FeedError)?;
    for request in requests {
        let key = SubscriptionKey {
            provider: "bbg",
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

fn text_arg(a: &[Arg], i: usize) -> Result<String, CellError> {
    let value = a.get(i).ok_or(CellError::Value)?.value.scalar();
    value
        .to_text()
        .map_err(|_| CellError::Value)
        .map(|text| text.to_string())
}

fn key_from_args(a: &[Arg]) -> Result<SubscriptionKey, CellError> {
    let symbol = text_arg(a, 0)?;
    let field = text_arg(a, 1)?;
    let mut overrides = Vec::new();
    let mut i = 2;
    while i < a.len() {
        let name = text_arg(a, i)?;
        i += 1;
        let value = text_arg(a, i)?;
        i += 1;
        overrides.push((name, value));
    }

    Ok(SubscriptionKey {
        provider: "bbg",
        symbol,
        field,
        overrides,
    })
}

fn bdp(a: &[Arg], _c: &mut dyn Ctx) -> Result<Value, CellError> {
    let key = key_from_args(a)?;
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

pub fn specs() -> Vec<FnSpec> {
    vec![bdp_spec()]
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

    #[test]
    fn bdp_spec_is_named_for_formula_registry() {
        let _guard = test_lock();
        let spec = bdp_spec();
        assert_eq!(spec.name, "BDP");
        assert_eq!(spec.min_args, 2);
    }

    #[test]
    fn bdp_store_supports_publishing_and_clearing() {
        let _guard = test_lock();
        assert!(publish_bdp("TEST Equity", "PX_LAST", Value::Number(123.45)).is_ok());

        let key = SubscriptionKey {
            provider: "bbg",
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
