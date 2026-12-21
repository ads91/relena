use egui::Ui;

const KEY_DIALOG_ID: &str = "relena_godel_key_dialog";
const REFRESH_REQUEST_ID: &str = "relena_godel_refresh_request";
const AUTO_REFRESH_INTERVAL_ID: &str = "relena_godel_auto_refresh_interval";

const REFRESH_OPTIONS: [(u64, &str); 4] = [
    (0, "Manual"),
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
];

pub fn controls(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            if ui.button("API Key...").clicked() {
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::unique(KEY_DIALOG_ID), true);
                });
            }
            if ui.button("Refresh Now").clicked() {
                ctx.data_mut(|data| {
                    data.insert_temp(egui::Id::unique(REFRESH_REQUEST_ID), true);
                });
            }
        });

        let mut interval = ctx.data(|data| {
            data.get_temp::<u64>(egui::Id::unique(AUTO_REFRESH_INTERVAL_ID))
                .unwrap_or(60)
        });
        ui.horizontal(|ui| {
            ui.label("GDP auto-refresh:");
            egui::ComboBox::from_id_salt("relena_godel_auto_refresh")
                .selected_text(
                    REFRESH_OPTIONS
                        .iter()
                        .find(|(seconds, _)| *seconds == interval)
                        .map_or("1 minute", |(_, label)| label),
                )
                .show_ui(ui, |ui| {
                    for (seconds, label) in REFRESH_OPTIONS {
                        ui.selectable_value(&mut interval, seconds, label);
                    }
                });
        });
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::unique(AUTO_REFRESH_INTERVAL_ID), interval);
        });
        ui.label("GDH history is refreshed manually.");
    });
}
