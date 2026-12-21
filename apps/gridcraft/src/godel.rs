use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gridcraft_core::{CellError, Value};
use gridcraft_functions::relena::godel::{self, CredentialSource, GodelRequest};
use serde_json::{Value as JsonValue, json};

const KEYCHAIN_SERVICE: &str = "relena-gridcraft";
const KEYCHAIN_ACCOUNT: &str = "godel-terminal-api-key";
const API_URL: &str = "https://api.godelterminal.com/v1-beta/panels";
pub const REFRESH_INTERVAL_NAME: &str = "_relena_godel_refresh_seconds";
pub const DEFAULT_REFRESH_INTERVAL_SECONDS: u64 = 60;

type RequestSender = mpsc::Sender<GodelRequest>;

const KEY_DIALOG_ID: &str = "relena_godel_key_dialog";
const REFRESH_REQUEST_ID: &str = "relena_godel_refresh_request";

#[derive(Default)]
struct AutoRefreshSchedule {
    interval_seconds: u64,
    deadline: Option<Instant>,
}

#[derive(Clone, Copy)]
pub struct RefreshSheet {
    pub sheet_uid: u64,
    pub interval_seconds: u64,
}

pub fn refresh_sheets(workbook: &gridcraft_engine::model::Workbook) -> Vec<RefreshSheet> {
    workbook
        .sheets
        .iter()
        .enumerate()
        .map(|(index, sheet)| {
            let interval_seconds = workbook
                .names
                .iter()
                .find(|name| {
                    name.name.eq_ignore_ascii_case(REFRESH_INTERVAL_NAME)
                        && name.scope == Some(index)
                })
                .and_then(|name| name.formula.trim().parse::<u64>().ok())
                .filter(|seconds| *seconds <= 86_400)
                .unwrap_or(DEFAULT_REFRESH_INTERVAL_SECONDS);
            RefreshSheet {
                sheet_uid: sheet.uid.get(),
                interval_seconds,
            }
        })
        .collect()
}

fn worker(ctx: &egui::Context) -> Result<&'static RequestSender, String> {
    static WORKER: OnceLock<Result<RequestSender, String>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|error| format!("could not create Godel HTTP client: {error}"))?;
            let (sender, receiver) = mpsc::channel::<GodelRequest>();
            let ctx = ctx.clone();
            thread::Builder::new()
                .name("relena-godel".to_string())
                .spawn(move || {
                    let mut last_request = None;
                    while let Ok(request) = receiver.recv() {
                        process_request(&client, &request, &mut last_request);
                        ctx.request_repaint();
                    }
                })
                .map_err(|error| format!("could not start Godel request worker: {error}"))?;
            Ok(sender)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub fn logic(ctx: &egui::Context, sheets: &[RefreshSheet]) {
    let refresh_requested =
        ctx.data_mut(|data| data.remove_temp::<u64>(egui::Id::unique(REFRESH_REQUEST_ID)));
    if let Some(sheet_uid) = refresh_requested
        && let Err(error) = godel::clear_cache_for_sheet(sheet_uid)
    {
        log::error!("Godel sheet cache could not be cleared: {error:?}");
    }

    auto_refresh(ctx, sheets);

    match godel::has_queued_requests() {
        Ok(true) => {
            let requests = match godel::take_requests() {
                Ok(requests) => requests,
                Err(error) => {
                    log::error!("Godel request queue could not be read: {error:?}");
                    return;
                }
            };
            let sender = match worker(ctx) {
                Ok(sender) => sender,
                Err(error) => {
                    log::error!("{error}");
                    for request in requests {
                        publish_error(&request, &error);
                    }
                    return;
                }
            };
            for request in requests {
                if let Err(error) = sender.send(request.clone()) {
                    let message = format!("Godel request worker stopped: {error}");
                    log::error!("{message}");
                    publish_error(&request, &message);
                }
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        Ok(false) => {}
        Err(error) => log::error!("Godel request queue status failed: {error:?}"),
    }
}

fn auto_refresh(ctx: &egui::Context, sheets: &[RefreshSheet]) {
    static SCHEDULES: OnceLock<Mutex<HashMap<u64, AutoRefreshSchedule>>> = OnceLock::new();
    let now = Instant::now();
    let mut refresh = Vec::new();
    let mut next_wake: Option<Duration> = None;
    let statuses = sheets
        .iter()
        .map(|sheet| {
            let has_cached = match godel::has_cached_latest_for_sheet(sheet.sheet_uid) {
                Ok(has_cached) => has_cached,
                Err(error) => {
                    log::error!("Godel cache status failed: {error:?}");
                    false
                }
            };
            let has_pending = match godel::has_pending_latest_for_sheet(sheet.sheet_uid) {
                Ok(has_pending) => has_pending,
                Err(error) => {
                    log::error!("Godel pending request status failed: {error:?}");
                    false
                }
            };
            (*sheet, has_cached, has_pending)
        })
        .collect::<Vec<_>>();
    let mut schedule = match SCHEDULES.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        Ok(schedule) => schedule,
        Err(error) => {
            log::error!("Godel refresh schedule lock failed: {error}");
            return;
        }
    };
    schedule.retain(|sheet_uid, _| sheets.iter().any(|sheet| sheet.sheet_uid == *sheet_uid));
    for (sheet, has_cached, has_pending) in statuses {
        let interval_seconds = sheet.interval_seconds;
        if interval_seconds == 0 || !has_cached {
            schedule.remove(&sheet.sheet_uid);
            continue;
        }
        let current = schedule.entry(sheet.sheet_uid).or_default();
        if current.interval_seconds != interval_seconds {
            current.interval_seconds = interval_seconds;
            current.deadline = None;
        }
        let deadline = *current
            .deadline
            .get_or_insert(now + Duration::from_secs(interval_seconds));
        if now >= deadline && !has_pending {
            current.deadline = Some(now + Duration::from_secs(interval_seconds));
            refresh.push(sheet.sheet_uid);
        } else {
            let wait = if has_pending {
                Duration::from_secs(1)
            } else {
                deadline.saturating_duration_since(now)
            };
            next_wake = Some(next_wake.map_or(wait, |next| next.min(wait)));
        }
    }
    drop(schedule);

    for sheet_uid in refresh {
        match godel::refresh_latest_cache_for_sheet(sheet_uid) {
            Ok(refreshed) if refreshed > 0 => ctx.request_repaint(),
            Ok(_) => {}
            Err(error) => log::error!("Godel latest values could not be refreshed: {error:?}"),
        }
    }
    if let Some(wait) = next_wake {
        ctx.request_repaint_after(wait);
    }
}

pub fn take_update_flag() -> Result<bool, String> {
    godel::take_update_flag().map_err(|error| format!("Godel update flag failed: {error:?}"))
}

pub fn clear_cache() -> Result<(), String> {
    godel::clear_cache().map_err(|error| format!("Godel cache could not be cleared: {error:?}"))
}

pub fn save_keychain_key(api_key: &str) -> Result<(), String> {
    if api_key.trim().is_empty() {
        return Err("The API key cannot be empty.".to_string());
    }
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
        .map_err(|error| format!("Could not open the system keychain entry: {error}"))?;
    entry
        .set_password(api_key.trim())
        .map_err(|error| format!("Could not save the API key to the system keychain: {error}"))
}

pub fn ui(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let dialog_id = egui::Id::unique(KEY_DIALOG_ID);
    let open_requested = ctx.data_mut(|data| data.remove_temp::<bool>(dialog_id).unwrap_or(false));
    let input_id = dialog_id.with("key_input");
    let status_id = dialog_id.with("key_status");
    let mut open =
        open_requested || ctx.data(|data| data.get_temp::<bool>(dialog_id).unwrap_or(false));

    if open {
        let mut api_key = ctx.data(|data| data.get_temp::<String>(input_id).unwrap_or_default());
        let mut status = ctx.data(|data| data.get_temp::<String>(status_id).unwrap_or_default());
        egui::Window::new("Godel Terminal credentials")
            .open(&mut open)
            .resizable(false)
            .show(&ctx, |ui| {
                ui.label("Save the API key to your operating system's secure keychain.");
                ui.label("The key is never written to the workbook.");
                ui.add(
                    egui::TextEdit::singleline(&mut api_key)
                        .password(true)
                        .hint_text("Godel API key"),
                );
                if ui.button("Save to keychain").clicked() {
                    match save_keychain_key(&api_key) {
                        Ok(()) => {
                            api_key.clear();
                            status = "API key saved in the system keychain.".to_string();
                            if let Err(error) = clear_cache() {
                                status = error;
                            }
                        }
                        Err(error) => status = error,
                    }
                }
                if !status.is_empty() {
                    ui.label(&status);
                }
                ui.label("Use the optional final formula argument to choose a source per formula.");
            });
        ctx.data_mut(|data| {
            data.insert_temp(input_id, if open { api_key } else { String::new() });
            data.insert_temp(status_id, status);
            data.insert_temp(dialog_id, open);
        });
    } else {
        ctx.data_mut(|data| {
            data.insert_temp(dialog_id, false);
        });
    }
}

fn process_request(
    client: &reqwest::blocking::Client,
    request: &GodelRequest,
    last_request: &mut Option<Instant>,
) {
    let api_key = match resolve_api_key(request.credential_source) {
        Ok(api_key) => api_key,
        Err(error) => {
            log::error!("Godel credential lookup failed: {error}");
            publish_error(request, &error);
            return;
        }
    };
    let body = request_body(request);
    let mut attempt = 0_u32;
    loop {
        wait_for_rate_limit(last_request);
        let response = client
            .post(API_URL)
            .bearer_auth(&api_key)
            .json(&body)
            .send();
        let response = match response {
            Ok(response) => response,
            Err(error) if attempt < 2 => {
                attempt += 1;
                thread::sleep(Duration::from_secs(1_u64 << (attempt - 1)));
                if attempt < 2 {
                    log::warn!("Godel request failed; retrying: {error}");
                }
                continue;
            }
            Err(error) => {
                let message = format!("Godel HTTP request failed: {error}");
                log::error!("{message}");
                publish_error(request, &message);
                return;
            }
        };
        let status = response.status();
        if status.is_success() {
            match response.json::<JsonValue>() {
                Ok(data) => match godel::response_value(request, &data) {
                    Ok(value) => {
                        if let Err(error) = godel::publish(request, value) {
                            log::error!("Godel response could not be published: {error:?}");
                        }
                    }
                    Err(error) => {
                        log::error!("Godel response was invalid: {error}");
                        publish_error(request, &error);
                    }
                },
                Err(error) => {
                    let message = format!("Godel response JSON could not be read: {error}");
                    log::error!("{message}");
                    publish_error(request, &message);
                }
            }
            return;
        }
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let body = response
            .text()
            .unwrap_or_else(|error| format!("<body unavailable: {error}>"));
        if (status.as_u16() == 429 || status.is_server_error()) && attempt < 2 {
            attempt += 1;
            let delay = retry_after.unwrap_or(1_u64 << (attempt - 1));
            log::warn!("Godel returned HTTP {status}; retrying after {delay}s");
            thread::sleep(Duration::from_secs(delay));
            continue;
        }
        let message = format!(
            "Godel API returned HTTP {status}: {}",
            body.chars().take(500).collect::<String>()
        );
        log::error!("{message}");
        publish_error(request, &message);
        return;
    }
}

fn request_body(request: &GodelRequest) -> JsonValue {
    let mut body = json!({
        "fields": [request.field],
        "selectors": { "symbols": [request.symbol] }
    });
    if let Some(from) = &request.from {
        body["from"] = json!(from);
        body["stop"] = json!(request.stop);
        body["freq"] = json!(request.frequency.as_deref().unwrap_or("1D"));
    } else {
        body["end"] = json!("now");
    }
    body
}

fn wait_for_rate_limit(last_request: &mut Option<Instant>) {
    if let Some(previous) = last_request
        && let Some(wait) = Duration::from_millis(1_100).checked_sub(previous.elapsed())
    {
        thread::sleep(wait);
    }
    *last_request = Some(Instant::now());
}

fn resolve_api_key(source: CredentialSource) -> Result<String, String> {
    match source {
        CredentialSource::Keychain => keychain_key()?.ok_or_else(|| {
            "No Godel API key is saved in the system keychain. Use 'Godel API key...' to save one."
                .to_string()
        }),
        CredentialSource::File => read_key_file()?.ok_or_else(|| {
            "No Godel API key file was found. Set GODEL_API_KEY_FILE or add .secrets/godel-terminal-api-key."
                .to_string()
        }),
        CredentialSource::Environment => environment_key()?.ok_or_else(|| {
            "GODEL_API_KEY is not set in the environment.".to_string()
        }),
        CredentialSource::Auto => {
            if let Some(key) = keychain_key()? {
                return Ok(key);
            }
            if let Some(key) = read_key_file()? {
                return Ok(key);
            }
            environment_key()?.ok_or_else(|| {
                "No Godel API key found in the system keychain, .secrets file, or GODEL_API_KEY environment variable."
                    .to_string()
            })
        }
    }
}

fn keychain_key() -> Result<Option<String>, String> {
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
        .map_err(|error| format!("Could not open the system keychain entry: {error}"))?;
    match entry.get_password() {
        Ok(key) if !key.trim().is_empty() => Ok(Some(key)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("Could not read the system keychain entry: {error}")),
    }
}

fn environment_key() -> Result<Option<String>, String> {
    match std::env::var("GODEL_API_KEY") {
        Ok(key) if !key.trim().is_empty() => Ok(Some(key.trim().to_string())),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err("GODEL_API_KEY is not valid Unicode.".to_string())
        }
    }
}

fn read_key_file() -> Result<Option<String>, String> {
    if let Some(path) = std::env::var_os("GODEL_API_KEY_FILE") {
        return read_key_file_at(&PathBuf::from(path));
    }
    let mut visited = std::collections::HashSet::new();
    for base in std::env::current_dir().ok().into_iter().chain(
        std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(PathBuf::from)),
    ) {
        for ancestor in base.ancestors() {
            let path = ancestor.join(".secrets/godel-terminal-api-key");
            if visited.insert(path.clone())
                && let Some(key) = read_key_file_at(&path)?
            {
                return Ok(Some(key));
            }
        }
    }
    Ok(None)
}

fn read_key_file_at(path: &std::path::Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(key) if !key.trim().is_empty() => Ok(Some(key.trim().to_string())),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "Could not read Godel API key file {}: {error}",
            path.display()
        )),
    }
}

fn publish_error(request: &GodelRequest, message: &str) {
    if let Err(error) = godel::publish(request, Value::Error(CellError::Value)) {
        log::error!("Godel request failure could not be published ({message}): {error:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn latest_request_uses_end_now() {
        let request = GodelRequest {
            symbol: "AAPL:US".to_string(),
            field: "PRICE".to_string(),
            from: None,
            stop: None,
            frequency: None,
            credential_source: CredentialSource::Auto,
            sheet_uid: None,
        };
        let body = request_body(&request);
        assert_eq!(body["end"], "now");
        assert_eq!(body["selectors"]["symbols"][0], "AAPL:US");
    }

    #[test]
    fn historical_request_keeps_exclusive_stop_and_frequency() {
        let request = GodelRequest {
            symbol: "AAPL:US".to_string(),
            field: "PRICE".to_string(),
            from: Some("2025-01-01".to_string()),
            stop: Some("2025-02-01".to_string()),
            frequency: Some("1D".to_string()),
            credential_source: CredentialSource::File,
            sheet_uid: None,
        };
        let body = request_body(&request);
        assert_eq!(body["from"], "2025-01-01");
        assert_eq!(body["stop"], "2025-02-01");
        assert_eq!(body["freq"], "1D");
    }

    #[test]
    fn refresh_settings_are_scoped_to_their_sheet() {
        let mut workbook = gridcraft_engine::model::Workbook::default();
        workbook
            .sheets
            .push(Arc::new(gridcraft_engine::model::Sheet::new("Second")));
        workbook.names.push(gridcraft_engine::model::DefinedName {
            name: REFRESH_INTERVAL_NAME.to_string(),
            scope: Some(1),
            formula: "30".to_string(),
            comment: String::new(),
            hidden: true,
        });

        let refresh_sheets = refresh_sheets(&workbook);
        assert_eq!(refresh_sheets.len(), 2);
        assert_eq!(
            refresh_sheets[0].interval_seconds,
            DEFAULT_REFRESH_INTERVAL_SECONDS
        );
        assert_eq!(refresh_sheets[1].interval_seconds, 30);
    }
}
