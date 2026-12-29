//! Export the selected serial pane, even when its device is offline.
use super::*;
use crate::display::ToastKind;
use crate::gpui_shell::toast::toast;
use crate::i18n::Message;
use gpui::Entity;
use gpui_component::menu::PopupMenuItem;

impl TerminalView {
    pub(in crate::gpui_shell) fn serial_export_item(
        view: &Entity<Self>,
        cx: &App,
    ) -> Option<PopupMenuItem> {
        let serial = view.read(cx).session.as_ref()?.serial.as_ref()?;
        let target = view.downgrade();
        Some(
            PopupMenuItem::new(
                crate::gpui_shell::config::ui_language(cx).text(Message::SerialExport),
            )
            .disabled(serial.exporting)
            .on_click(move |_, window, cx| {
                let _ = target.update(cx, |view, cx| view.export_serial(window, cx));
            }),
        )
    }

    pub(super) fn export_serial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(serial) = self.session.as_mut().and_then(|s| s.serial.as_mut()) else { return };
        if serial.exporting {
            return;
        }
        serial.exporting = true;
        let transcript = serial.transcript.clone();
        let directory = crate::platform::dirs::home_dir().unwrap_or_else(|| ".".into());
        let filename =
            format!("Pebrel-Serial-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let picker = cx.prompt_for_new_path(&directory, Some(&filename));
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(path))) => Some(
                    executor
                        .spawn(async move {
                            transcript
                                .export(&path)
                                .map(|()| path)
                                .map_err(|error| error.to_string())
                        })
                        .await,
                ),
                Ok(Err(error)) => Some(Err(error.to_string())),
                _ => None,
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if let Some(serial) = view.session.as_mut().and_then(|s| s.serial.as_mut()) {
                    serial.exporting = false;
                }
                cx.notify();
                let language = crate::gpui_shell::config::ui_language(cx);
                match result {
                    Some(Ok(path)) => toast(
                        window,
                        cx,
                        ToastKind::Success,
                        language.format(
                            Message::SerialExported,
                            &[("path", &path.display().to_string())],
                        ),
                    ),
                    Some(Err(error)) => toast(
                        window,
                        cx,
                        ToastKind::Warning,
                        language.format(Message::SerialExportFailed, &[("error", &error)]),
                    ),
                    None => {},
                }
            });
        })
        .detach();
        cx.notify();
    }
}
