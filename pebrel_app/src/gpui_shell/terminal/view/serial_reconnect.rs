//! A serial tab owns one grid and one event mailbox across device lifetimes.
use super::*;
use crate::gpui_shell::prelude::*;
use crate::i18n::Message;
use pebrel_terminal::event_loop::{EventLoopSender, Notifier};

impl TerminalView {
    pub(in crate::gpui_shell::terminal) fn serial_destination(&self) -> Option<&str> {
        match &self.session_launch {
            crate::session::LaunchSession::Serial { destination, .. } => Some(destination),
            _ => None,
        }
    }

    pub(super) fn connect_serial(&mut self, cx: &mut Context<Self>) {
        if self.serial_connect_task.is_some() || self.exited.is_none() {
            return;
        }
        let Some(destination) = self.serial_destination().map(str::to_owned) else { return };
        let language = crate::gpui_shell::config::ui_language(cx);
        self.exited = Some(language.text(Message::SerialConnecting).to_owned());
        // Opening may wait on the driver. Only a live view can start workers.
        // Dropping the task also drops any prepared but unattached handles.
        let open = cx
            .background_executor()
            .spawn(async move { crate::serial_session::prepare(&destination) });
        self.serial_connect_task = Some(cx.spawn(async move |this, cx| {
            let result = open.await;
            let _ = this.update(cx, |view, cx| {
                let Some(session) = view.session.as_ref() else { return };
                let Some(serial) = session.serial.as_deref() else { return };
                let result = result.and_then(|port| {
                    crate::serial_session::spawn_session(
                        port,
                        Arc::clone(&session.term),
                        serial.proxy.clone(),
                        serial.transcript.clone(),
                    )
                });
                view.finish_serial_connect(result, cx);
            });
        }));
        cx.notify();
    }

    fn finish_serial_connect(
        &mut self,
        result: std::io::Result<EventLoopSender>,
        cx: &mut Context<Self>,
    ) {
        self.serial_connect_task = None;
        match result {
            Ok(sender) => {
                let Some(session) = self.session.as_mut() else { return };
                session.notifier = Notifier(sender);
                session.notifier.on_resize(self.window_size);
                self.exited = None;
                self.restart_cursor_blink(cx);
            },
            Err(error) => {
                self.exited =
                    Some(crate::gpui_shell::config::ui_language(cx).format(
                        Message::TerminalSerialStartFailed,
                        &[("error", &error.to_string())],
                    ));
            },
        }
        cx.notify();
    }

    pub(super) fn handle_serial_disconnect_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked_text.is_some() || self.answer_reader.is_some() {
            return;
        }
        let key = &event.keystroke;
        let mods = &key.modifiers;
        if key.key.eq_ignore_ascii_case("r")
            && !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.function
        {
            cx.stop_propagation();
            if !event.is_held {
                self.connect_serial(cx);
            }
        } else if mods.control && mods.shift && key.key == "c" {
            self.copy_selection(true, window, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn serial_disconnect_notice(
        &self,
        destination: &str,
        status: &str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let language = crate::gpui_shell::config::ui_language(cx);
        let opening = self.serial_connect_task.is_some();
        let retry = Button::new("serial-retry")
            .debug_selector(|| "serial-retry".into())
            .label(language.text(Message::SerialReconnect))
            .small()
            .primary()
            .disabled(opening)
            .loading(opening)
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_handle.focus(window, cx);
                this.connect_serial(cx);
            }));
        let exporting =
            self.session.as_ref().and_then(|s| s.serial.as_ref()).is_some_and(|s| s.exporting);
        let export = Button::new("serial-export")
            .debug_selector(|| "serial-export".into())
            .label(language.text(Message::SerialExport))
            .small()
            .disabled(exporting)
            .loading(exporting)
            .on_click(cx.listener(|this, _, window, cx| this.export_serial(window, cx)));
        let close = Button::new("serial-close")
            .debug_selector(|| "serial-close".into())
            .label(language.text(Message::CommonClose))
            .small()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalViewEvent::RequestClose)));
        h_flex()
            .id("serial-disconnected")
            .debug_selector(|| "serial-disconnected".into())
            .absolute()
            .bottom_2()
            .left_2()
            .right_2()
            .flex_wrap()
            .items_center()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().foreground)
            .text_sm()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(155.0))
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::serial_session::display_name(destination).to_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if opening {
                                cx.theme().muted_foreground
                            } else {
                                cx.theme().danger
                            })
                            .child(status.to_owned()),
                    ),
            )
            .child(h_flex().gap_2().flex_wrap().child(retry).child(export).child(close))
            .into_any_element()
    }
}

#[cfg(all(test, feature = "gpui-test-support"))]
mod tests;
