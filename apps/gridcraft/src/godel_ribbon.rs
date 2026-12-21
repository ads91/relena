use std::sync::Arc;

use egui::Ui;
use gridcraft_engine::model::DefinedName;

use crate::SheetApp;

const KEY_DIALOG_ID: &str = "relena_godel_key_dialog";
const REFRESH_REQUEST_ID: &str = "relena_godel_refresh_request";
const REFRESH_INTERVAL_NAME: &str = "_relena_godel_refresh_seconds";
const DEFAULT_REFRESH_INTERVAL_SECONDS: u64 = 60;

const REFRESH_OPTIONS: [(u64, &str); 5] = [
    (0, "Manual"),
    (5, "5 seconds"),
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
];

pub fn controls(app: &mut SheetApp, ui: &mut Ui) {
    let active_sheet = app.session.active().and_then(|doc| {
        let sheet_index = doc.wb.active_sheet();
        let sheet = doc.wb.sheet(sheet_index)?;
        let interval = doc
            .wb
            .names
            .iter()
            .find(|name| {
                name.name.eq_ignore_ascii_case(REFRESH_INTERVAL_NAME)
                    && name.scope == Some(sheet_index)
            })
            .and_then(|name| name.formula.trim().parse::<u64>().ok())
            .filter(|seconds| *seconds <= 86_400)
            .unwrap_or(DEFAULT_REFRESH_INTERVAL_SECONDS);
        Some((
            doc.uid,
            sheet_index,
            sheet.uid.get(),
            sheet.name.clone(),
            interval,
        ))
    });
    let Some((doc_uid, sheet_index, sheet_uid, sheet_name, mut interval)) = active_sheet else {
        ui.label("Open a workbook to configure Godel refresh.");
        return;
    };

    let ctx = ui.ctx().clone();
    ui.vertical(|ui| {
        let mut save_error = None;
        ui.horizontal(|ui| {
            if ui.button("API Key...").clicked() {
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::unique(KEY_DIALOG_ID), true);
                });
            }
            if ui.button("Refresh This Sheet").clicked() {
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::unique(REFRESH_REQUEST_ID), sheet_uid);
                });
            }
            ui.label(format!("Sheet: {sheet_name}"));
        });

        let previous_interval = interval;
        ui.horizontal(|ui| {
            ui.label("GDP refresh:");
            egui::ComboBox::from_id_salt(("relena_godel_auto_refresh", doc_uid, sheet_uid))
                .selected_text(refresh_label(interval))
                .show_ui(ui, |ui| {
                    for (seconds, label) in REFRESH_OPTIONS {
                        ui.selectable_value(&mut interval, seconds, label);
                    }
                });
            let mut custom_seconds = if interval == 0 { 60 } else { interval };
            let response = ui.add(
                egui::DragValue::new(&mut custom_seconds)
                    .range(1..=86_400)
                    .suffix(" sec"),
            );
            if response.changed() {
                interval = custom_seconds;
            }
            response.on_hover_text("Set a custom GDP refresh interval in seconds.");
        });

        if interval != previous_interval
            && let Err(error) = save_refresh_interval(app, sheet_index, interval)
        {
            log::error!("Godel sheet refresh setting could not be saved: {error}");
            save_error = Some(error);
        }
        if let Some(error) = save_error {
            ui.label(error);
        }
    });
}

fn refresh_label(interval_seconds: u64) -> String {
    REFRESH_OPTIONS
        .iter()
        .find(|(seconds, _)| *seconds == interval_seconds)
        .map_or_else(
            || format!("Custom ({interval_seconds} sec)"),
            |(_, label)| (*label).to_string(),
        )
}

fn save_refresh_interval(
    app: &mut SheetApp,
    sheet_index: usize,
    interval_seconds: u64,
) -> Result<(), String> {
    let doc = app
        .session
        .active_mut()
        .ok_or_else(|| "No active workbook is available.".to_string())?;
    if doc.read_only_source.is_some() {
        return Err(
            "The workbook is read-only, so its Godel refresh setting cannot be saved.".to_string(),
        );
    }

    let workbook = Arc::make_mut(&mut doc.wb);
    if sheet_index >= workbook.sheets.len() {
        return Err(
            "The active sheet changed before its Godel setting could be saved.".to_string(),
        );
    }
    workbook.names.retain(|name| {
        !(name.name.eq_ignore_ascii_case(REFRESH_INTERVAL_NAME) && name.scope == Some(sheet_index))
    });
    workbook.names.push(DefinedName {
        name: REFRESH_INTERVAL_NAME.to_string(),
        scope: Some(sheet_index),
        formula: interval_seconds.to_string(),
        comment: String::new(),
        hidden: true,
    });
    doc.revision = doc.revision.wrapping_add(1);
    Ok(())
}
