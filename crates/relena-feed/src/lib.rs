//! Relena Peacecraft market-data formula extensions.

use std::collections::HashMap;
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
    subscriptions: HashMap<SubscriptionKey, u64>,
}

fn store() -> &'static RwLock<MarketStore> {
    static STORE: OnceLock<RwLock<MarketStore>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(MarketStore::default()))
}

pub fn publish_bdp(symbol: &str, field: &str, value: Value) {
    publish_bdp_with_overrides(symbol, field, &[], value);
}

pub fn publish_bdp_with_overrides(
    symbol: &str,
    field: &str,
    overrides: &[(&str, &str)],
    value: Value,
) {
    let key = SubscriptionKey {
        provider: "bbg",
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    if let Ok(mut store) = store().write() {
        store.values.insert(key, value);
    }
}

pub fn clear_bdp(symbol: &str, field: &str) {
    clear_bdp_with_overrides(symbol, field, &[]);
}

pub fn clear_bdp_with_overrides(symbol: &str, field: &str, overrides: &[(&str, &str)]) {
    let key = SubscriptionKey {
        provider: "bbg",
        symbol: symbol.to_string(),
        field: field.to_string(),
        overrides: overrides
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    };
    if let Ok(mut store) = store().write() {
        store.values.remove(&key);
    }
}

pub fn subscription_count() -> usize {
    store()
        .read()
        .map_or(0, |store| store.subscriptions.len())
}

fn text_arg(a: &[Arg], i: usize) -> Result<String, CellError> {
    let value = a.get(i).ok_or(CellError::Value)?.value.scalar();
    value.to_text().map_err(|_| CellError::Value).map(|text| text.to_string())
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
    if let Ok(mut store) = store().write() {
        let subscriptions = store.subscriptions.entry(key.clone()).or_insert(0);
        *subscriptions = subscriptions.saturating_add(1);
        if let Some(value) = store.values.get(&key) {
            return Ok(value.clone());
        }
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
                    Ok(value) => value,
                    Err(error) => Value::Error(error),
                }
            }
            w
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bdp_spec_is_named_and_registered_for_external_integration() {
        let spec = bdp_spec();
        assert_eq!(spec.name, "BDP");
        assert_eq!(spec.min_args, 2);
    }

    #[test]
    fn bdp_store_supports_publishing_and_clearing() {
        publish_bdp("TEST Equity", "PX_LAST", Value::Number(123.45));

        let key = SubscriptionKey {
            provider: "bbg",
            symbol: "TEST Equity".to_string(),
            field: "PX_LAST".to_string(),
            overrides: Vec::new(),
        };
        assert_eq!(store().read().ok().and_then(|store| store.values.get(&key).cloned()), Some(Value::Number(123.45)));

        clear_bdp("TEST Equity", "PX_LAST");
        assert!(store().read().ok().is_none_or(|store| !store.values.contains_key(&key)));
    }

    #[test]
    fn bdp_store_supports_override_keys() {
        publish_bdp_with_overrides(
            "TEST Bond",
            "YLD_YTM_BID",
            &[("PricingSource", "X")],
            Value::Number(4.25),
        );

        let key = SubscriptionKey {
            provider: "bbg",
            symbol: "TEST Bond".to_string(),
            field: "YLD_YTM_BID".to_string(),
            overrides: vec![("PricingSource".to_string(), "X".to_string())],
        };
        assert_eq!(store().read().ok().and_then(|store| store.values.get(&key).cloned()), Some(Value::Number(4.25)));

        clear_bdp_with_overrides("TEST Bond", "YLD_YTM_BID", &[("PricingSource", "X")]);
    }
}
