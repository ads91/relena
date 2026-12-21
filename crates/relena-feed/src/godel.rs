//! Godel Terminal spreadsheet formulas and their asynchronous request queue.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{OnceLock, RwLock};

use gridcraft_core::{Array, CellError, Value};

use super::{Arg, Category, Ctx, FnSpec};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CredentialSource {
    #[default]
    Auto,
    Keychain,
    File,
    Environment,
}

impl CredentialSource {
    fn parse(value: &str) -> Result<Self, CellError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "keychain" => Ok(Self::Keychain),
            "file" | "secrets" => Ok(Self::File),
            "environment" | "env" => Ok(Self::Environment),
            _ => Err(CellError::Value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GodelRequest {
    pub symbol: String,
    pub field: String,
    pub from: Option<String>,
    pub stop: Option<String>,
    pub frequency: Option<String>,
    pub credential_source: CredentialSource,
    pub sheet_uid: Option<u64>,
}

#[derive(Default)]
struct GodelStore {
    values: HashMap<GodelRequest, Value>,
    pending: HashSet<GodelRequest>,
    requests: VecDeque<GodelRequest>,
    updated: bool,
}

fn store() -> &'static RwLock<GodelStore> {
    static STORE: OnceLock<RwLock<GodelStore>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(GodelStore::default()))
}

pub fn take_requests() -> Result<Vec<GodelRequest>, CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    Ok(store.requests.drain(..).collect())
}

pub fn has_queued_requests() -> Result<bool, CellError> {
    store()
        .read()
        .map(|store| !store.requests.is_empty())
        .map_err(|_| CellError::Calc)
}

pub fn publish(request: &GodelRequest, value: Value) -> Result<(), CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    store.pending.remove(request);
    store.values.insert(request.clone(), value);
    store.updated = true;
    Ok(())
}

pub fn clear_cache() -> Result<(), CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    store.values.clear();
    store.updated = true;
    Ok(())
}

pub fn clear_cache_for_sheet(sheet_uid: u64) -> Result<(), CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    store
        .values
        .retain(|request, _| request.sheet_uid != Some(sheet_uid));
    store.updated = true;
    Ok(())
}

pub fn has_cached_latest_for_sheet(sheet_uid: u64) -> Result<bool, CellError> {
    store()
        .read()
        .map(|store| {
            store
                .values
                .keys()
                .any(|request| request.sheet_uid == Some(sheet_uid) && request.from.is_none())
        })
        .map_err(|_| CellError::Calc)
}

pub fn has_pending_latest_for_sheet(sheet_uid: u64) -> Result<bool, CellError> {
    store()
        .read()
        .map(|store| {
            store
                .pending
                .iter()
                .any(|request| request.sheet_uid == Some(sheet_uid) && request.from.is_none())
        })
        .map_err(|_| CellError::Calc)
}

pub fn refresh_latest_cache_for_sheet(sheet_uid: u64) -> Result<usize, CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    let previous_len = store.values.len();
    store
        .values
        .retain(|request, _| request.sheet_uid != Some(sheet_uid) || request.from.is_some());
    let refreshed = previous_len - store.values.len();
    store.updated |= refreshed > 0;
    Ok(refreshed)
}

pub fn take_update_flag() -> Result<bool, CellError> {
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    Ok(std::mem::take(&mut store.updated))
}

fn text_arg(args: &[Arg], index: usize) -> Result<String, CellError> {
    args.get(index)
        .ok_or(CellError::Value)?
        .value
        .scalar()
        .to_text()
        .map(|text| text.to_string())
        .map_err(|_| CellError::Value)
}

fn date_arg(args: &[Arg], index: usize, ctx: &dyn Ctx) -> Result<String, CellError> {
    let value = args.get(index).ok_or(CellError::Value)?.value.scalar();
    match value {
        Value::Number(serial) => {
            let date = gridcraft_core::date::datetime_from_serial(ctx.date_system(), serial)
                .ok_or(CellError::Value)?;
            Ok(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
                date.year, date.month, date.day, date.hour, date.minute, date.second, date.milli
            ))
        }
        _ => {
            let text = value
                .to_text()
                .map(|text| text.to_string())
                .map_err(|_| CellError::Value)?;
            if text.len() == 10
                && text.as_bytes().get(4) == Some(&b'-')
                && text.as_bytes().get(7) == Some(&b'-')
            {
                Ok(format!("{text}T00:00:00Z"))
            } else {
                Ok(text)
            }
        }
    }
}

fn request_from_args(
    args: &[Arg],
    ctx: &dyn Ctx,
    historical: bool,
) -> Result<GodelRequest, CellError> {
    let symbol = text_arg(args, 0)?;
    let field = text_arg(args, 1)?;
    let (from, stop, frequency, source_index) = if historical {
        let from = date_arg(args, 2, ctx)?;
        let stop = date_arg(args, 3, ctx)?;
        if args.len() == 5 {
            match CredentialSource::parse(&text_arg(args, 4)?) {
                Ok(source) => {
                    return Ok(GodelRequest {
                        symbol,
                        field,
                        from: Some(from),
                        stop: Some(stop),
                        frequency: Some("1D".to_string()),
                        credential_source: source,
                        sheet_uid: ctx.sheet_uid(),
                    });
                }
                Err(_) => (Some(from), Some(stop), Some(text_arg(args, 4)?), 5),
            }
        } else {
            let frequency = if args.len() >= 6 {
                text_arg(args, 4)?
            } else {
                "1D".to_string()
            };
            (Some(from), Some(stop), Some(frequency), 5)
        }
    } else {
        (None, None, None, 2)
    };
    let credential_source = if args.len() > source_index {
        CredentialSource::parse(&text_arg(args, source_index)?)?
    } else {
        CredentialSource::default()
    };
    Ok(GodelRequest {
        symbol,
        field,
        from,
        stop,
        frequency,
        credential_source,
        sheet_uid: ctx.sheet_uid(),
    })
}

fn evaluate(args: &[Arg], ctx: &dyn Ctx, historical: bool) -> Result<Value, CellError> {
    let request = request_from_args(args, ctx, historical)?;
    let mut store = store().write().map_err(|_| CellError::Calc)?;
    if let Some(value) = store.values.get(&request) {
        return Ok(value.clone());
    }
    if store.pending.insert(request.clone()) {
        store.requests.push_back(request);
    }
    Err(CellError::NA)
}

fn gdp(args: &[Arg], ctx: &mut dyn Ctx) -> Value {
    evaluate(args, ctx, false).unwrap_or_else(Value::Error)
}

fn gdh(args: &[Arg], ctx: &mut dyn Ctx) -> Value {
    evaluate(args, ctx, true).unwrap_or_else(Value::Error)
}

pub fn specs() -> Vec<FnSpec> {
    vec![
        FnSpec {
            name: "GDP",
            min_args: 2,
            max_args: 3,
            category: Category::AddIn,
            volatile: true,
            scalar_args: &[true],
            value_args: &[],
            signature: "GDP(symbol, field, [credential_source])",
            description: "Returns a latest Godel Terminal market-data value. The optional credential source is auto, keychain, file, or environment; no key is stored in the workbook.",
            imp: gdp,
        },
        FnSpec {
            name: "GDH",
            min_args: 4,
            max_args: 6,
            category: Category::AddIn,
            volatile: true,
            scalar_args: &[true],
            value_args: &[],
            signature: "GDH(symbol, field, from, stop, [frequency], [credential_source])",
            description: "Spills Godel Terminal historical observations as a date/value table. Stop is exclusive; frequency defaults to 1D. Dates may be Excel serials or ISO-8601 text.",
            imp: gdh,
        },
    ]
}

pub fn response_value(
    request: &GodelRequest,
    response: &serde_json::Value,
) -> Result<Value, String> {
    if response.get("nextCursor").is_some() {
        return Err(
            "Godel returned a paginated history; narrow the GDH date range to one page."
                .to_string(),
        );
    }
    let times = response
        .get("time")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "Godel response omitted the time axis".to_string())?;
    let data = response
        .get("data")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "Godel response omitted the data grid".to_string())?;
    if request.from.is_none() {
        let value = data
            .first()
            .and_then(serde_json::Value::as_array)
            .and_then(|assets| assets.first())
            .and_then(serde_json::Value::as_array)
            .and_then(|fields| fields.first())
            .ok_or_else(|| "Godel latest response had no value cell".to_string())?;
        return Ok(json_value(value, false));
    }

    let mut cells = Vec::with_capacity((times.len() + 1).saturating_mul(2));
    cells.push(Value::from("Date"));
    cells.push(Value::from(request.field.clone()));
    for (index, time) in times.iter().enumerate() {
        let millis = time
            .as_i64()
            .ok_or_else(|| "Godel response contained an invalid timestamp".to_string())?;
        let serial = millis as f64 / 86_400_000.0 + 25_569.0;
        let date =
            gridcraft_core::date::datetime_from_serial(gridcraft_core::DateSystem::D1900, serial)
                .ok_or_else(|| "Godel timestamp was outside the supported range".to_string())?;
        cells.push(Value::from(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            date.year, date.month, date.day, date.hour, date.minute, date.second, date.milli
        )));
        let value = data
            .get(index)
            .and_then(serde_json::Value::as_array)
            .and_then(|assets| assets.first())
            .and_then(serde_json::Value::as_array)
            .and_then(|fields| fields.first())
            .ok_or_else(|| "Godel response data grid did not match its time axis".to_string())?;
        cells.push(json_value(value, true));
    }
    let rows = times.len() + 1;
    let array = Array::new(rows, 2, cells)
        .ok_or_else(|| "Godel response could not be represented as a table".to_string())?;
    Ok(Value::from(array))
}

fn json_value(value: &serde_json::Value, allow_empty: bool) -> Value {
    match value {
        serde_json::Value::Null if allow_empty => Value::Empty,
        serde_json::Value::Null => Value::Error(CellError::NA),
        serde_json::Value::Number(number) => number
            .as_f64()
            .filter(|number| number.is_finite())
            .map(Value::Number)
            .unwrap_or(Value::Error(CellError::Num)),
        serde_json::Value::String(text) => Value::from(text.clone()),
        serde_json::Value::Bool(boolean) => Value::Bool(*boolean),
        _ => Value::Error(CellError::Value),
    }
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

    struct TestCtx(Option<u64>);

    impl Ctx for TestCtx {
        fn date_system(&self) -> DateSystem {
            DateSystem::D1904
        }

        fn sheet_uid(&self) -> Option<u64> {
            self.0
        }

        fn now_serial(&self) -> f64 {
            0.0
        }

        fn random(&mut self) -> f64 {
            0.0
        }
    }

    fn evaluate_formula(name: &str, values: &[Value]) -> Value {
        evaluate_formula_on_sheet(name, values, None)
    }

    fn evaluate_formula_on_sheet(name: &str, values: &[Value], sheet_uid: Option<u64>) -> Value {
        let args = values.iter().cloned().map(Arg::val).collect::<Vec<_>>();
        let mut ctx = TestCtx(sheet_uid);
        let spec = specs()
            .into_iter()
            .find(|spec| spec.name == name)
            .unwrap_or_else(|| panic!("missing {name} spec"));
        (spec.imp)(&args, &mut ctx)
    }

    #[test]
    fn gdp_deduplicates_and_isolates_credential_sources() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let args = [
            Value::from("AAPL:US"),
            Value::from("PRICE"),
            Value::from("file"),
        ];
        assert_eq!(evaluate_formula("GDP", &args), Value::Error(CellError::NA));
        assert_eq!(evaluate_formula("GDP", &args), Value::Error(CellError::NA));
        let requests = take_requests().unwrap_or_default();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].credential_source, CredentialSource::File);
        assert!(publish(&requests[0], Value::Number(12.5)).is_ok());
        assert_eq!(evaluate_formula("GDP", &args), Value::Number(12.5));
    }

    #[test]
    fn gdp_cache_is_independent_per_sheet() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let args = [Value::from("AAPL:US"), Value::from("PRICE")];
        assert_eq!(
            evaluate_formula_on_sheet("GDP", &args, Some(11)),
            Value::Error(CellError::NA)
        );
        assert_eq!(
            evaluate_formula_on_sheet("GDP", &args, Some(22)),
            Value::Error(CellError::NA)
        );
        let requests = take_requests().unwrap_or_default();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().any(|request| request.sheet_uid == Some(11)));
        assert!(requests.iter().any(|request| request.sheet_uid == Some(22)));
        let first = requests
            .iter()
            .find(|request| request.sheet_uid == Some(11))
            .unwrap_or_else(|| panic!("missing first sheet request"));
        assert!(publish(first, Value::Number(12.5)).is_ok());
        assert_eq!(
            evaluate_formula_on_sheet("GDP", &args, Some(11)),
            Value::Number(12.5)
        );
        assert_eq!(
            evaluate_formula_on_sheet("GDP", &args, Some(22)),
            Value::Error(CellError::NA)
        );
        assert_eq!(has_pending_latest_for_sheet(22), Ok(true));
    }

    #[test]
    fn gdh_converts_1904_serials_and_defaults_to_daily() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let args = [
            Value::from("AAPL:US"),
            Value::from("PRICE"),
            Value::Number(0.0),
            Value::Number(1.0),
        ];
        assert_eq!(evaluate_formula("GDH", &args), Value::Error(CellError::NA));
        let requests = take_requests().unwrap_or_default();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].from.as_deref(),
            Some("1904-01-01T00:00:00.000Z")
        );
        assert_eq!(
            requests[0].stop.as_deref(),
            Some("1904-01-02T00:00:00.000Z")
        );
        assert_eq!(requests[0].frequency.as_deref(), Some("1D"));
    }

    #[test]
    fn gdh_accepts_credential_source_without_explicit_frequency() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let args = [
            Value::from("AAPL:US"),
            Value::from("PRICE"),
            Value::from("2025-01-01"),
            Value::from("2025-02-01"),
            Value::from("file"),
        ];
        assert_eq!(evaluate_formula("GDH", &args), Value::Error(CellError::NA));
        let requests = take_requests().unwrap_or_default();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].frequency.as_deref(), Some("1D"));
        assert_eq!(requests[0].credential_source, CredentialSource::File);
    }

    #[test]
    fn gdh_normalizes_date_only_text_to_utc_midnight() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let args = [
            Value::from("AAPL:US"),
            Value::from("PRICE"),
            Value::from("2025-01-01"),
            Value::from("2025-02-01"),
        ];
        assert_eq!(evaluate_formula("GDH", &args), Value::Error(CellError::NA));
        let requests = take_requests().unwrap_or_default();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].from.as_deref(), Some("2025-01-01T00:00:00Z"));
        assert_eq!(requests[0].stop.as_deref(), Some("2025-02-01T00:00:00Z"));
    }

    #[test]
    fn historical_response_spills_iso_dates_and_missing_values() {
        let request = GodelRequest {
            symbol: "AAPL:US".to_string(),
            field: "PRICE".to_string(),
            from: Some("2025-01-01".to_string()),
            stop: Some("2025-01-03".to_string()),
            frequency: Some("1D".to_string()),
            credential_source: CredentialSource::Auto,
            sheet_uid: Some(0),
        };
        let response = serde_json::json!({
            "time": [1735689600000_i64, 1735776000000_i64],
            "data": [[[100.5]], [[null]]]
        });
        let value = response_value(&request, &response);
        let Value::Array(array) = value.unwrap_or(Value::Empty) else {
            panic!("expected a two-column array");
        };
        assert_eq!((array.rows, array.cols), (3, 2));
        assert_eq!(array.get(0, 0), Some(&Value::from("Date")));
        assert_eq!(
            array.get(1, 0),
            Some(&Value::from("2025-01-01T00:00:00.000Z"))
        );
        assert_eq!(array.get(1, 1), Some(&Value::Number(100.5)));
        assert_eq!(array.get(2, 1), Some(&Value::Empty));
    }

    #[test]
    fn automatic_refresh_invalidates_latest_values_but_keeps_history() {
        let _guard = test_lock();
        assert!(clear_cache().is_ok());
        let latest = GodelRequest {
            symbol: "LATEST:US".to_string(),
            field: "PRICE".to_string(),
            from: None,
            stop: None,
            frequency: None,
            credential_source: CredentialSource::Auto,
            sheet_uid: Some(0),
        };
        let history = GodelRequest {
            symbol: "HISTORY:US".to_string(),
            field: "PRICE".to_string(),
            from: Some("2025-01-01".to_string()),
            stop: Some("2025-02-01".to_string()),
            frequency: Some("1D".to_string()),
            credential_source: CredentialSource::Auto,
            sheet_uid: Some(0),
        };
        let other_sheet_latest = GodelRequest {
            sheet_uid: Some(1),
            ..latest.clone()
        };
        assert!(publish(&latest, Value::Number(1.0)).is_ok());
        assert!(publish(&history, Value::Number(2.0)).is_ok());
        assert!(publish(&other_sheet_latest, Value::Number(3.0)).is_ok());
        assert!(store().write().is_ok_and(|mut store| {
            store.pending.insert(latest.clone());
            true
        }));
        assert_eq!(has_pending_latest_for_sheet(0), Ok(true));
        assert!(store().write().is_ok_and(|mut store| {
            store.pending.remove(&latest);
            true
        }));
        assert_eq!(has_pending_latest_for_sheet(0), Ok(false));
        assert_eq!(refresh_latest_cache_for_sheet(0), Ok(1));
        let store = store().read();
        assert!(
            store
                .as_ref()
                .is_ok_and(|store| !store.values.contains_key(&latest)
                    && store.values.contains_key(&history)
                    && store.values.contains_key(&other_sheet_latest))
        );
    }
}
